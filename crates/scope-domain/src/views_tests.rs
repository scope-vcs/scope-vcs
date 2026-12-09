use super::{
    fixtures::{assigned, builtin_with, view, zone},
    *,
};

#[test]
fn view_and_zone_ids_share_one_grammar() {
    for valid in ["a", "public", "a_1-z", &"a".repeat(32)] {
        assert_eq!(ViewId::parse(valid).unwrap().as_str(), valid);
        let zone = ZoneId::parse(valid).unwrap();
        assert_eq!(
            serde_json::from_str::<ZoneId>(&serde_json::to_string(&zone).unwrap()).unwrap(),
            zone
        );
    }
    for invalid in ["", "1a", "A", "a.b", "a/b", &"a".repeat(33)] {
        assert!(ViewId::parse(invalid).is_err());
        assert!(ZoneId::parse(invalid).is_err());
    }
    assert!(ZoneId::parse("permissioned").is_ok());
}

#[test]
fn views_validate_zones_ids_names_and_readers() {
    let zones = |ids: &[&str]| ids.iter().map(|id| zone(id)).collect::<Vec<_>>();
    let with = |extra: Vec<ViewDefinition>| {
        Views::builtin()
            .iter()
            .cloned()
            .chain(extra)
            .collect::<Vec<_>>()
    };
    let full_only = vec![Views::builtin().get(&ViewId::private()).unwrap().clone()];
    assert!(Views::new(zones(&["vault"]), full_only.clone()).is_ok());
    let agent = assigned("agent", &["public", "agent"]);
    let views = Views::new(
        zones(&["public", "agent", "private"]),
        with(vec![agent.clone()]),
    )
    .unwrap();
    assert_eq!(views.get(&view("agent")), Some(&agent));
    assert_eq!(views.display_name(&view("gone")), "gone");

    let builtin_zones = zones(&["public", "private"]);
    let rejected = [
        ("no zones", Vec::new(), full_only.clone()),
        ("duplicate zone", zones(&["private", "private"]), full_only),
        ("no views", builtin_zones.clone(), Vec::new()),
        (
            "duplicate id",
            builtin_zones.clone(),
            with(vec![assigned("public", &[])]),
        ),
        ("empty name", builtin_zones.clone(), {
            let mut extra = assigned("agent", &[]);
            extra.name = "  ".into();
            with(vec![extra])
        }),
        ("duplicate name", builtin_zones.clone(), {
            let mut extra = assigned("agent", &[]);
            extra.name = " public ".into();
            with(vec![extra])
        }),
        (
            "unknown zone",
            builtin_zones.clone(),
            with(vec![assigned("agent", &["missing"])]),
        ),
        (
            "reserved legacy address",
            builtin_zones.clone(),
            with(vec![assigned("permissioned", &[])]),
        ),
        ("second full view", builtin_zones.clone(), {
            let mut extra = assigned("agent", &[]);
            extra.zones = ViewZones::All;
            with(vec![extra])
        }),
        ("second anyone view", builtin_zones.clone(), {
            let mut extra = assigned("agent", &[]);
            extra.readers = ViewReaders::Anyone;
            with(vec![extra])
        }),
        ("no full view", builtin_zones.clone(), {
            let mut definitions = with(vec![]);
            definitions[1].zones = ViewZones::Some(BTreeSet::new());
            definitions
        }),
        ("full view with anyone readers", builtin_zones.clone(), {
            let mut definitions = with(vec![]);
            definitions.remove(0);
            definitions[0].readers = ViewReaders::Anyone;
            definitions
        }),
        (
            "no zone only the full view reads",
            builtin_zones,
            with(vec![assigned("agent", &["private"])]),
        ),
    ];
    for (reason, zones, definitions) in rejected {
        assert!(Views::new(zones, definitions).is_err(), "{reason}");
    }
}

#[test]
fn sixty_four_zones_and_views_fit_the_masks() {
    let ids = (0..Views::MAX_ZONES - 2)
        .map(|index| format!("z{index}"))
        .collect::<Vec<_>>();
    let zones = ["public"]
        .into_iter()
        .chain(ids.iter().map(String::as_str))
        .chain(["private"])
        .collect::<Vec<_>>();
    let custom = ids
        .iter()
        .map(|id| assigned(&format!("v-{id}"), &[id.as_str()]))
        .collect::<Vec<_>>();
    let views = builtin_with(&zones, custom.clone());
    let last = view(&format!("v-{}", ids[ids.len() - 1]));
    assert_eq!(views.zones().len(), Views::MAX_ZONES);
    assert_eq!(views.iter().count(), Views::MAX_VIEWS);
    assert_eq!(views.view_mask(&last), 1 << 63);
    assert_eq!(views.view_zones(views.full()).len(), Views::MAX_ZONES);
    assert!(views.reads_zone(views.full(), &zone("private")));
    assert!(views.reads_zone(&last, &zone(&ids[ids.len() - 1])));
    assert_eq!(
        views.views_in_mask(views.zone_reader_mask(&zone(&ids[ids.len() - 1]))),
        [views.full(), &last]
    );
    assert_eq!(views.full_only_zone(), &zone("private"));

    let mut too_many = zones.iter().map(|id| zone(id)).collect::<Vec<_>>();
    too_many.push(zone("extra"));
    assert!(Views::new(too_many, views.iter().cloned().collect()).is_err());
    let mut extra = custom;
    extra.push(assigned("extra", &[]));
    assert!(
        Views::new(
            views.zones().to_vec(),
            Views::builtin().iter().cloned().chain(extra).collect()
        )
        .is_err()
    );
}

#[test]
fn shows_follows_zone_access_but_hides_control_paths_from_partial_views() {
    let views = Views::builtin();
    let (public, private) = (ViewId::public(), ViewId::private());
    let control = ScopePath::parse("/.scope/secret").unwrap();
    let file = ScopePath::parse("/README.md").unwrap();
    assert!(!views.shows(&public, &control, &ZoneId::public()));
    assert!(views.shows(&private, &control, &ZoneId::public()));
    assert!(views.shows(&public, &file, &ZoneId::public()));
    assert!(!views.shows(&public, &file, &ZoneId::private()));
}
