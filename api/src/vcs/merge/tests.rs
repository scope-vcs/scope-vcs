use super::*;

fn zone(name: &str) -> ZoneId {
    ZoneId::parse(name).unwrap()
}

fn postgres(kind: PostgresErrorKind) -> PostgresError {
    PostgresError {
        kind,
        message: "commit failed".into(),
    }
}

#[test]
fn committed_merges_keep_their_slabs() {
    let change_id = ChangeId::random().unwrap();
    let committed = BTreeMap::from([(
        zone("public"),
        CommittedZone {
            parent_seq: 3,
            zone_seq: 4,
        },
    )]);
    let frontier = BTreeMap::from([(zone("public"), 3), (zone("private"), 9)]);
    let response = committed_response(frontier, &committed, change_id, 2);
    assert_eq!(
        response.frontier,
        BTreeMap::from([(zone("public"), 4), (zone("private"), 9)])
    );
    let landed = Ok(Landing::Committed(response));
    assert!(matches!(slab_cleanup(&landed), SlabCleanup::Keep));
}

#[test]
fn uncommitted_merges_discard_slabs_unless_the_commit_is_ambiguous() {
    let unchanged = Ok(Landing::NotCommitted(MergeOutcome::Landed(MergeResponse {
        change_id: None,
        frontier: BTreeMap::new(),
        merged_paths: 0,
        conflicts: Vec::new(),
    })));
    assert!(matches!(slab_cleanup(&unchanged), SlabCleanup::Discard));
    let refused = Err(Abort::Api(ApiError::bad_request("bad merge")));
    assert!(matches!(slab_cleanup(&refused), SlabCleanup::Discard));
    for kind in [PostgresErrorKind::Internal, PostgresErrorKind::Conflict] {
        let failed = Err(Abort::Commit(postgres(kind)));
        assert!(matches!(
            slab_cleanup(&failed),
            SlabCleanup::DiscardUnlessAmbiguous(error) if error.kind == kind
        ));
    }
}

#[test]
fn merge_plans_enforce_output_budget_across_zones() {
    use crate::error::ErrorKind;
    use scope_vcs::{ZoneEntry, blob_id};

    let base: &[u8] = b"one\ntwo\nthree\nfour\nfive\n";
    let main: &[u8] = b"ONE\ntwo\nthree\nfour\nfive\n";
    let req_a: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_A\n";
    let req_b: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_B\n";
    let blobs = BTreeMap::from([
        (blob_id(base), base.to_vec()),
        (blob_id(main), main.to_vec()),
        (blob_id(req_a), req_a.to_vec()),
        (blob_id(req_b), req_b.to_vec()),
    ]);
    let make_plan = |zone_name: &str, raw_path: &str, req: &[u8]| {
        let path = ScopePath::parse(raw_path).unwrap();
        let entry = |bytes: &[u8]| ZoneEntry {
            path: path.clone(),
            mode: FileMode::Regular,
            object_id: blob_id(bytes),
            size_bytes: bytes.len() as u64,
        };
        ZonePlan {
            zone: zone(zone_name),
            head: 2,
            base_seq: 1,
            history: PathHistory {
                current: BTreeMap::from([(
                    path.clone(),
                    NativePathState {
                        last_seq: 2,
                        entry: Some(entry(main)),
                    },
                )]),
                base: BTreeMap::from([(
                    path.clone(),
                    NativePathState {
                        last_seq: 1,
                        entry: Some(entry(base)),
                    },
                )]),
                overlay: BTreeMap::new(),
            },
            ops: vec![DeltaOp::Upsert {
                path,
                mode: FileMode::Regular,
                object_id: blob_id(req),
                size_bytes: req.len() as u64,
            }],
        }
    };
    let one_merged_len = b"ONE\ntwo\nthree\nfour\nFIVE_A\n".len() as u64;
    let plans = vec![
        make_plan("public", "/a.txt", req_a),
        make_plan("private", "/b.txt", req_b),
    ];
    let error = match merge_plans_with_limit(plans, &blobs, one_merged_len) {
        Ok(_) => panic!("expected payload too large"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::PayloadTooLarge);
}
