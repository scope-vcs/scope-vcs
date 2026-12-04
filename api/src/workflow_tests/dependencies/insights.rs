use super::*;

fn reachability_output() -> AnalyzerOutput {
    let edge = |source: &str, target: &str| DependencyEdge {
        source_path: source.into(),
        target_path: target.into(),
        kind: DependencyEdgeKind::Import,
    };
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.to_string(),
        analyzed_files: [
            "src/main.ts",
            "src/a.ts",
            "src/b.ts",
            "internal/c.ts",
            "src/a.test.ts",
            "src/test-helper.ts",
            "src/orphan.ts",
        ]
        .into_iter()
        .map(Into::into)
        .collect(),
        unsupported_files: Vec::new(),
        edges: vec![
            edge("src/main.ts", "src/a.ts"),
            edge("src/a.ts", "src/b.ts"),
            edge("src/b.ts", "internal/c.ts"),
            edge("src/a.test.ts", "src/test-helper.ts"),
        ],
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    }
}

fn statuses(reachability: &serde_json::Value) -> Vec<(String, String)> {
    reachability["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["path"].as_str().unwrap().to_string(),
                entry["status"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

async fn what_if(state: &AppState, body: serde_json::Value, authorization: &str) -> Response {
    api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/dependencies/what-if",
        Some(authorization),
        Some(&body.to_string()),
    )
    .await
}

fn moves(moves: &[(&str, &str)]) -> serde_json::Value {
    serde_json::json!({
        "moves": moves
            .iter()
            .map(|(path, target_zone)| serde_json::json!({ "path": path, "target_zone": target_zone }))
            .collect::<Vec<_>>(),
    })
}

fn crossing_pairs(findings: &serde_json::Value) -> Vec<(String, String)> {
    findings
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                finding["source_path"].as_str().unwrap().to_string(),
                finding["target_path"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn reachability_reports_each_profile_from_the_cached_graph() {
    let state = dependency_fixture("dependency-reachability").await;
    let pending = read_dependency_json(&state, "/reachability").await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["reachability"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, reachability_output()).await;
    let all = read_dependency_json(&state, "/reachability?profile=all").await;
    assert_eq!(all, read_dependency_json(&state, "/reachability").await);
    assert_eq!(all["status"], "Ready");
    let all = &all["reachability"];
    assert_eq!(all["commit_oid"], head_oid);
    assert_eq!(all["profile"], "All");
    assert_eq!(
        all["roots"],
        serde_json::json!([
            {"path": "src/a.test.ts", "kind": "Test", "source": "test file convention"},
            {"path": "src/main.ts", "kind": "FrameworkRoute", "source": "src entry convention"},
        ])
    );
    assert_eq!(all["reachable_count"], 6);
    assert_eq!(all["no_known_references_count"], 1);
    assert_eq!(all["unknown_count"], 0);
    assert!(statuses(all).contains(&("src/orphan.ts".into(), "NoKnownReferences".into())));
    assert!(statuses(all).contains(&("src/test-helper.ts".into(), "Reachable".into())));

    let production = read_dependency_json(&state, "/reachability?profile=production").await;
    let production = &production["reachability"];
    assert_eq!(production["profile"], "Production");
    assert_eq!(production["reachable_count"], 4);
    assert_eq!(production["no_known_references_count"], 3);
    let secret = production["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "internal/c.ts")
        .unwrap();
    assert_eq!(
        secret["witness_path"],
        serde_json::json!(["src/main.ts", "src/a.ts", "src/b.ts", "internal/c.ts"])
    );
    assert_eq!(secret["root"]["path"], "src/main.ts");
    assert!(
        statuses(production).contains(&("src/test-helper.ts".into(), "NoKnownReferences".into()))
    );

    assert_eq!(
        read_dependency_json(&state, "/reachability?profile=All").await["reachability"],
        *all
    );
    assert_eq!(
        read_dependency_json(&state, "/reachability?profile=Production").await["reachability"],
        *production
    );
    for suffix in [
        "/reachability?profile=PRODUCTION",
        "/reachability?profile=tests",
    ] {
        assert_eq!(
            read_dependencies(&state, suffix, Some(&bearer_header()))
                .await
                .status(),
            StatusCode::BAD_REQUEST,
            "{suffix}"
        );
    }
    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let response = read_dependencies(&state, "/reachability", Some(&outsider)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        !response_json(response)
            .await
            .to_string()
            .contains("internal/c.ts")
    );
    assert_eq!(
        read_dependencies(&state, "/reachability", None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn reachability_starts_from_package_entries_the_analyzer_discovered() {
    let state = dependency_fixture("dependency-package-roots").await;
    let edge = |source: &str, target: &str| DependencyEdge {
        source_path: source.into(),
        target_path: target.into(),
        kind: DependencyEdgeKind::Import,
    };
    let output = AnalyzerOutput {
        analyzed_files: vec![
            "src/custom-entry.ts".into(),
            "src/custom-dep.ts".into(),
            "internal/c.ts".into(),
        ],
        edges: vec![
            edge("src/custom-entry.ts", "src/custom-dep.ts"),
            edge("src/custom-dep.ts", "internal/c.ts"),
        ],
        discovered_roots: vec![DependencyRoot::new(
            "src/custom-entry.ts",
            DependencyRootKind::PackageEntry,
            "package.json#main",
        )],
        ..reachability_output()
    };
    complete_analysis(&state, output).await;

    let production = read_dependency_json(&state, "/reachability?profile=production").await;
    let production = &production["reachability"];
    assert_eq!(
        production["roots"],
        serde_json::json!([
            {"path": "src/custom-entry.ts", "kind": "PackageEntry", "source": "package.json#main"},
        ])
    );
    assert_eq!(
        statuses(production),
        [
            ("internal/c.ts".into(), "Reachable".into()),
            ("src/custom-dep.ts".into(), "Reachable".into()),
            ("src/custom-entry.ts".into(), "Reachable".into()),
        ]
    );
}

#[tokio::test]
async fn visibility_what_if_simulates_moves_and_validates_requests() {
    let state = dependency_fixture("dependency-what-if").await;
    let owner = bearer_header();
    let pending = what_if(&state, moves(&[("internal/c.ts", "public")]), &owner).await;
    assert_eq!(pending.status(), StatusCode::OK);
    let pending = response_json(pending).await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["what_if"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, map_output()).await;
    let publish = expect_json(
        what_if(&state, moves(&[("/internal/c.ts", "public")]), &owner).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(publish["status"], "Ready");
    let publish = &publish["what_if"];
    assert_eq!(publish["commit_oid"], head_oid);
    assert_eq!(publish["before_crossing_count"], 1);
    assert_eq!(publish["after_crossing_count"], 0);
    assert_eq!(publish["before_anyone_count"], 1);
    assert_eq!(publish["after_anyone_count"], 0);
    assert_eq!(crossing_pairs(&publish["introduced_crossings"]), []);
    assert_eq!(
        crossing_pairs(&publish["resolved_crossings"]),
        [("src/b.ts".into(), "internal/c.ts".into())]
    );
    assert_eq!(publish["after_matrix"]["total_crossings"], 0);

    let hide = expect_json(
        what_if(&state, moves(&[("src/b.ts", "private")]), &owner).await,
        StatusCode::OK,
    )
    .await;
    let hide = &hide["what_if"];
    assert_eq!(hide["before_crossing_count"], 1);
    assert_eq!(hide["after_crossing_count"], 1);
    assert_eq!(
        crossing_pairs(&hide["introduced_crossings"]),
        [("src/a.ts".into(), "src/b.ts".into())]
    );
    assert_eq!(
        crossing_pairs(&hide["resolved_crossings"]),
        [("src/b.ts".into(), "internal/c.ts".into())]
    );

    let too_many = vec![("src/a.ts", "public"); 65];
    for body in [
        moves(&[("internal/c.ts", "missing")]),
        moves(&[]),
        moves(&too_many),
        moves(&[("../internal/c.ts", "public")]),
        moves(&[("/.scope/config.json", "public")]),
    ] {
        assert_eq!(
            what_if(&state, body.clone(), &owner).await.status(),
            StatusCode::BAD_REQUEST,
            "{body}"
        );
    }
    assert_eq!(
        what_if(&state, moves(&too_many[..64]), &owner)
            .await
            .status(),
        StatusCode::OK
    );
    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let response = what_if(&state, moves(&[("internal/c.ts", "public")]), &outsider).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        !response_json(response)
            .await
            .to_string()
            .contains("internal/c.ts")
    );
    let empty_outsider = what_if(&state, moves(&[]), &outsider).await;
    assert_eq!(empty_outsider.status(), StatusCode::NOT_FOUND);
}
