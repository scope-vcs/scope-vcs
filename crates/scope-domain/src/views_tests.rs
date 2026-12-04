use super::{
    fixtures::{assigned, builtin_with, monorepo, view, zone},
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
fn builtins_serialize_and_validate_as_one_contract() {
    let views = Views::builtin();
    let json = serde_json::json!({
        "zones": ["public", "private"],
        "views": [
            {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
            {"id":"private","name":"Private","zones":"all","readers":"assigned"}
        ]
    });
    assert_eq!(serde_json::to_value(&views).unwrap(), json);
    assert_eq!(serde_json::from_value::<Views>(json).unwrap(), views);
    assert_eq!(views.full_only_zone(), &ZoneId::private());
    assert!(
        serde_json::from_value::<Views>(serde_json::json!({
            "zones": ["private"],
            "views": [{"id":"private","name":"Private","zones":"all","readers":"members"}]
        }))
        .is_err()
    );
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
fn any_ids_may_name_the_full_and_open_views() {
    let mut everything = assigned("everything", &[]);
    everything.zones = ViewZones::All;
    let mut open = assigned("open", &["docs"]);
    open.readers = ViewReaders::Anyone;
    let views = Views::new(
        vec![zone("docs"), zone("team"), zone("vault")],
        vec![
            assigned("team", &["docs", "team"]),
            everything,
            assigned("alpha", &["team"]),
            open,
        ],
    )
    .unwrap();
    assert_eq!(
        views
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<Vec<_>>(),
        ["open", "everything", "team", "alpha"]
    );
    assert!(views.is_full(&view("everything")));
    assert!(views.is_anyone(&view("open")));
    assert_eq!(views.full_only_zone(), &zone("vault"));
    assert_eq!(views.readable_views(None), [&view("open")]);
    assert_eq!(
        views.views_in_mask(views.exposed_views_mask(&zone("docs"), &zone("team"))),
        [&view("open")]
    );

    let views = Views::new(
        vec![zone("vault")],
        vec![Views::builtin().get(&ViewId::private()).unwrap().clone()],
    )
    .unwrap();
    let rules = ScopePath::parse("/.scope/RULES.md").unwrap();
    assert!(views.readable_views(None).is_empty());
    assert!(views.shows(&view("anyone-else"), &rules, &zone("vault")));
}

#[test]
fn overlapping_agents_read_only_their_zones() {
    let views = monorepo();
    let reads = |reader: &str| {
        views
            .zones()
            .iter()
            .filter(|zone| views.reads_zone(&view(reader), zone))
            .map(ZoneId::as_str)
            .collect::<Vec<_>>()
    };
    assert_eq!(reads("public"), ["public"]);
    assert_eq!(
        reads("frontend-agent"),
        ["public", "shared", "ui-kit", "frontend"]
    );
    assert_eq!(reads("backend-agent"), ["public", "shared", "backend"]);
    assert_eq!(reads("partner-a"), ["public", "partner"]);
    assert_eq!(
        reads("private"),
        views.zones().iter().map(ZoneId::as_str).collect::<Vec<_>>()
    );
    assert!(reads("gone").is_empty());
    assert_eq!(
        views.view_zones(&view("backend-agent")),
        [zone("public"), zone("shared"), zone("backend")].into()
    );
    assert_eq!(
        views.views_in_mask(views.zone_reader_mask(&zone("ui-kit"))),
        [
            &view("private"),
            &view("frontend-agent"),
            &view("mobile-agent"),
            &view("lead")
        ]
    );
    assert_eq!(
        views.views_in_mask(views.exposed_views_mask(&zone("shared"), &zone("ui-kit"))),
        [&view("backend-agent")]
    );
    assert!(views.narrows_zone(&zone("ui-kit"), &zone("shared")));
    assert!(!views.narrows_zone(&zone("shared"), &zone("ui-kit")));
    assert_eq!(
        views.narrow_zone(&zone("shared"), &zone("ui-kit")),
        zone("ui-kit")
    );
    assert_eq!(
        views.narrow_zone(&zone("frontend"), &zone("backend")),
        zone("private")
    );
}

#[test]
fn views_read_requests_of_self_full_anyone_and_strict_zone_subsets() {
    let views = monorepo();
    let readable = |reader: Option<&str>| {
        views
            .readable_views(reader.map(view).as_ref())
            .into_iter()
            .map(ViewId::as_str)
            .collect::<Vec<_>>()
    };
    assert_eq!(readable(None), ["public"]);
    assert_eq!(readable(Some("public")), ["public"]);
    assert_eq!(
        readable(Some("frontend-agent")),
        ["public", "frontend-agent"]
    );
    assert_eq!(readable(Some("backend-agent")), ["public", "backend-agent"]);
    assert_eq!(readable(Some("partner-a")), ["public", "partner-a"]);
    assert_eq!(
        readable(Some("lead")),
        [
            "public",
            "frontend-agent",
            "backend-agent",
            "mobile-agent",
            "lead"
        ]
    );
    assert_eq!(
        readable(Some("private")),
        views
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<Vec<_>>()
    );
    assert!(readable(Some("gone")).is_empty());
    assert!(!views.may_read_view(&view("lead"), &view("private")));
    assert!(!views.may_read_view(&view("frontend-agent"), &view("lead")));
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
