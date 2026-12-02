use super::*;

#[test]
fn view_id_parsing_and_json() {
    for valid in ["a", "public", "a_1-z", &"a".repeat(32)] {
        let id = ViewId::parse(valid).unwrap();
        assert_eq!(id.as_str(), valid);
        assert_eq!(
            serde_json::from_str::<ViewId>(&serde_json::to_string(&id).unwrap()).unwrap(),
            id
        );
    }
    for invalid in ["", "1a", "A", "a.b", "a/b", &"a".repeat(33)] {
        assert!(ViewId::parse(invalid).is_err());
    }
}

fn id(value: &str) -> ViewId {
    ViewId::parse(value).unwrap()
}

fn custom(value: &str, name: &str, includes: &[&str]) -> ViewDefinition {
    ViewDefinition {
        id: id(value),
        name: name.into(),
        includes: ViewIncludes::Some(includes.iter().map(|value| id(value)).collect()),
        readers: ViewReaders::Assigned,
    }
}

fn with(extra: Vec<ViewDefinition>) -> Vec<ViewDefinition> {
    let mut definitions = Vec::<ViewDefinition>::from(Views::builtin());
    definitions.extend(extra);
    definitions
}

#[test]
fn builtins_serialize_and_validate_as_one_contract() {
    let views = Views::builtin();
    assert_eq!(
        serde_json::to_value(&views).unwrap(),
        serde_json::json!([
            {"id":"public","name":"Public","includes":[],"readers":"anyone"},
            {"id":"private","name":"Private","includes":"all","readers":"assigned"}
        ])
    );
    assert_eq!(
        serde_json::from_value::<Views>(serde_json::to_value(&views).unwrap()).unwrap(),
        views
    );
    assert!(
        serde_json::from_value::<Views>(serde_json::json!([
            {"id":"private","name":"Private","includes":"all","readers":"members"}
        ]))
        .is_err()
    );
}

#[test]
fn custom_views_validate_ids_names_includes_and_readers() {
    let agent = custom("agent", "Agent", &["public"]);
    let views = Views::new(with(vec![agent.clone()])).unwrap();
    assert_eq!(views.get(&id("agent")), Some(&agent));
    assert!(
        Views::new(vec![
            Vec::<ViewDefinition>::from(Views::builtin())[1].clone()
        ])
        .is_ok()
    );
    assert!(Views::new(Vec::new()).is_err());

    let rejected = [
        ("duplicate id", with(vec![custom("public", "Other", &[])])),
        ("empty name", with(vec![custom("agent", "  ", &[])])),
        (
            "duplicate name",
            with(vec![custom("agent", " public ", &[])]),
        ),
        (
            "unknown include",
            with(vec![custom("agent", "Agent", &["missing"])]),
        ),
        (
            "includes the full view",
            with(vec![custom("agent", "Agent", &["private"])]),
        ),
        (
            "reserved legacy address",
            with(vec![custom("permissioned", "Legacy", &[])]),
        ),
        ("second full view", {
            let mut extra = custom("agent", "Agent", &[]);
            extra.includes = ViewIncludes::All;
            with(vec![extra])
        }),
        ("second anyone view", {
            let mut extra = custom("agent", "Agent", &[]);
            extra.readers = ViewReaders::Anyone;
            with(vec![extra])
        }),
        ("no full view", {
            let mut definitions = with(vec![]);
            definitions[1].includes = ViewIncludes::Some(BTreeSet::new());
            definitions
        }),
        ("full view with anyone readers", {
            let mut full = Vec::<ViewDefinition>::from(Views::builtin())[1].clone();
            full.readers = ViewReaders::Anyone;
            vec![full]
        }),
    ];
    for (reason, definitions) in rejected {
        assert!(Views::new(definitions).is_err(), "{reason}");
    }
}

#[test]
fn legacy_include_cycles_load_but_fail_the_acyclic_check() {
    for (reason, definitions, members) in [
        (
            "includes itself",
            with(vec![custom("agent", "Agent", &["agent"])]),
            &["agent"][..],
        ),
        (
            "include cycle",
            with(vec![
                custom("agent", "Agent", &["review"]),
                custom("review", "Review", &["ops"]),
                custom("ops", "Ops", &["agent", "public"]),
            ]),
            &["agent", "ops", "public", "review"][..],
        ),
    ] {
        let views =
            serde_json::from_value::<Views>(serde_json::to_value(&definitions).unwrap()).unwrap();
        assert!(
            views
                .validate_acyclic()
                .unwrap_err()
                .message
                .ends_with("includes itself"),
            "{reason}"
        );
        assert_eq!(
            views
                .labels(&id("agent"))
                .iter()
                .map(ViewId::as_str)
                .collect::<Vec<_>>(),
            members,
            "{reason}"
        );
    }
    assert!(Views::builtin().validate_acyclic().is_ok());
}

#[test]
fn any_ids_may_name_the_full_and_open_views() {
    let mut everything = custom("everything", "Everything", &[]);
    everything.includes = ViewIncludes::All;
    let mut open = custom("open", "Open", &[]);
    open.readers = ViewReaders::Anyone;
    let team = custom("team", "Team", &["open"]);
    let views = Views::new(vec![team, everything, open]).unwrap();
    assert_eq!(
        views
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<Vec<_>>(),
        ["open", "everything", "team"]
    );
    assert!(views.is_full(&id("everything")));
    assert!(views.is_anyone(&id("open")));
    assert!(!views.is_anyone(&id("team")));
    assert_eq!(views.readable_by(None), [&id("open")]);
    assert_eq!(
        views.views_in_mask(views.exposed_views_mask(&id("open"), &id("team"))),
        [&id("open")]
    );

    let mut private_only = custom("vault", "Vault", &[]);
    private_only.includes = ViewIncludes::All;
    let views = Views::new(vec![private_only]).unwrap();
    let rules = ScopePath::parse("/.scope/RULES.md").unwrap();
    assert!(views.anyone().is_none());
    assert!(views.shows(&id("vault"), &rules, &id("vault")));
    assert!(views.shows(&id("anyone-else"), &rules, &id("vault")));
}

fn reference_labels(views: &Views, view: &ViewId) -> BTreeSet<ViewId> {
    let mut labels = BTreeSet::new();
    let mut pending = vec![view.clone()];
    while let Some(id) = pending.pop() {
        if !labels.insert(id.clone()) {
            continue;
        }
        if let Some(definition) = views.get(&id) {
            match &definition.includes {
                ViewIncludes::All => pending.extend(views.iter().map(|item| item.id.clone())),
                ViewIncludes::Some(included) => pending.extend(included.iter().cloned()),
            }
        }
    }
    labels
}

#[test]
fn bitmasks_match_transitive_includes() {
    let views = Views::new(with(vec![
        custom("agent", "Agent", &["public"]),
        custom("review", "Review", &["agent"]),
        custom("ops", "Ops", &[]),
        custom("audit", "Audit", &["review", "ops"]),
    ]))
    .unwrap();
    let ids = views
        .iter()
        .map(|definition| definition.id.clone())
        .chain([id("gone")])
        .collect::<Vec<_>>();
    for reader in &ids {
        let expected = reference_labels(&views, reader);
        assert_eq!(views.labels(reader), expected, "{reader}");
        for label in &ids {
            assert_eq!(
                views.may_read(reader, label),
                expected.contains(label),
                "{reader} reads {label}"
            );
            let readers = ids
                .iter()
                .filter(|view| views.get(view).is_some())
                .filter(|view| reference_labels(&views, view).contains(label))
                .collect::<Vec<_>>();
            assert_eq!(
                views.views_in_mask(views.reader_mask(label)),
                readers,
                "readers of {label}"
            );
        }
    }
    assert_eq!(views.narrow_view(&id("review"), &id("agent")), id("review"));
    assert_eq!(views.narrow_view(&id("ops"), &id("agent")), *views.full());
}

#[test]
fn a_seventeenth_view_is_refused() {
    let extra = |count: usize| {
        (0..count)
            .map(|index| custom(&format!("view{index}"), &format!("View {index}"), &[]))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        Views::new(with(extra(14))).unwrap().iter().count(),
        Views::MAX_VIEWS
    );
    assert!(Views::new(with(extra(15))).is_err());
}

#[test]
fn built_in_views_come_first_and_custom_views_keep_their_order() {
    let mut definitions = vec![
        custom("zeta", "Zeta", &[]),
        custom("agent", "Agent", &["public"]),
    ];
    definitions.extend(
        Vec::<ViewDefinition>::from(Views::builtin())
            .into_iter()
            .rev(),
    );
    let views = Views::new(definitions).unwrap();
    assert_eq!(
        views
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<Vec<_>>(),
        ["public", "private", "zeta", "agent"]
    );
}

#[test]
fn readers_and_names_follow_the_definitions() {
    let views = Views::new(with(vec![
        custom("agent", "Agent", &["public"]),
        custom("review", "Review", &["agent"]),
    ]))
    .unwrap();
    assert_eq!(views.readable_by(None), [&ViewId::public()]);
    assert_eq!(
        views.readable_by(Some(&id("review"))),
        [&ViewId::public(), &id("agent"), &id("review")]
    );
    assert_eq!(views.readable_by(Some(&ViewId::private())).len(), 4);
    assert!(views.may_read(&id("review"), &ViewId::public()));
    assert!(!views.may_read(&id("agent"), &id("review")));
    assert_eq!(views.display_name(&id("agent")), "Agent");
    assert_eq!(views.display_name(&id("gone")), "gone");
    let private_only = Views::new(vec![
        Vec::<ViewDefinition>::from(Views::builtin())[1].clone(),
    ])
    .unwrap();
    assert!(private_only.readable_by(None).is_empty());
}

#[test]
fn labels_and_read_access_follow_includes() {
    let views = Views::builtin();
    let public = ViewId::public();
    let private = ViewId::private();
    assert_eq!(views.labels(&public), BTreeSet::from([public.clone()]));
    assert_eq!(
        views.labels(&private),
        BTreeSet::from([public.clone(), private.clone()])
    );
    assert!(views.may_read(&private, &public));
    assert!(!views.may_read(&public, &private));
    let control = ScopePath::parse("/.scope/secret").unwrap();
    let file = ScopePath::parse("/README.md").unwrap();
    assert!(!views.shows(&public, &control, &public));
    assert!(views.shows(&private, &control, &public));
    assert!(views.shows(&public, &file, &public));
    assert!(!views.shows(&public, &file, &private));
}
