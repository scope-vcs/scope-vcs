use super::*;

fn zone(name: &str) -> ZoneId {
    ZoneId::parse(name).unwrap()
}

fn plans_in_two_zones() -> (Vec<ZonePlan>, BTreeMap<ObjectId, Vec<u8>>) {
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
    let plans = vec![
        make_plan("public", "/a.txt", req_a),
        make_plan("private", "/b.txt", req_b),
    ];
    (plans, blobs)
}

#[test]
fn merge_plans_enforce_output_budget_across_zones() {
    use crate::error::ErrorKind;

    let one_merged_len = b"ONE\ntwo\nthree\nfour\nFIVE_A\n".len() as u64;
    let (plans, blobs) = plans_in_two_zones();
    let error = match merge_plans_within(plans, &blobs, one_merged_len, MergeWork::default()) {
        Ok(_) => panic!("expected payload too large"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::PayloadTooLarge);
}

#[test]
fn the_zones_of_a_request_share_its_work_limit() {
    let conflicts = |steps| {
        let (plans, blobs) = plans_in_two_zones();
        let merges = merge_plans_within(plans, &blobs, u64::MAX, MergeWork::new(0, steps));
        let merges = merges.unwrap_or_else(|error| panic!("{}", error.operator_diagnostic()));
        merges.values().flat_map(|merge| &merge.conflicts).count()
    };
    assert_eq!(conflicts(1_000), 1);
    assert_eq!(conflicts(2_000), 0);
}
