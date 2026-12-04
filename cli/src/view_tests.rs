use super::*;
use scope_domain::repo_config::RepoConfigFileRule;

fn id(value: &str) -> ViewId {
    ViewId::parse(value).unwrap()
}

fn zone(value: &str) -> ZoneId {
    ZoneId::parse(value).unwrap()
}

fn edit(args: &[&str]) -> ViewEdit {
    match ViewArgs::try_parse_from(std::iter::once("view").chain(args.iter().copied()))
        .unwrap()
        .command
    {
        ViewCommand::Edit(edit) => edit,
        ViewCommand::List => panic!("expected an edit"),
    }
}

fn add(config: RepoConfig, args: &[&str]) -> RepoConfig {
    apply_view_command(config, &edit(args)).unwrap()
}

fn error(config: RepoConfig, args: &[&str]) -> String {
    apply_view_command(config, &edit(args))
        .unwrap_err()
        .to_string()
}

fn with_agent() -> RepoConfig {
    let config = add(
        RepoConfig::with_default_zone(zone("private")),
        &["add-zone", "src"],
    );
    add(
        config,
        &[
            "add", "agent", "--name", "Agent", "--zone", "public", "--zone", "src",
        ],
    )
}

#[test]
fn add_appends_an_assigned_view_after_the_builtins() {
    let config = with_agent();
    let agent = config.views().get(&id("agent")).unwrap();
    assert_eq!(agent.name, "Agent");
    assert_eq!(agent.readers, ViewReaders::Assigned);
    assert_eq!(
        agent.zones,
        ViewZones::Some([zone("public"), zone("src")].into())
    );
    assert_eq!(
        config.views().zones(),
        [zone("public"), zone("private"), zone("src")]
    );
    assert_eq!(
        config
            .views()
            .iter()
            .map(|view| view.id.as_str())
            .collect::<Vec<_>>(),
        ["public", "private", "agent"]
    );
}

#[test]
fn rename_changes_only_the_name() {
    let before = with_agent();
    let after = add(before.clone(), &["rename", "agent", "  Agents "]);
    let mut expected = before.views().iter().cloned().collect::<Vec<_>>();
    expected[2].name = "Agents".into();
    assert_eq!(after.views().iter().cloned().collect::<Vec<_>>(), expected);
    assert_eq!(after.files, before.files);
}

#[test]
fn zones_adds_and_removes_shown_zones() {
    let config = add(with_agent(), &["add-zone", "docs"]);
    let config = add(config, &["zones", "agent", "--add", "docs"]);
    assert!(config.views().reads_zone(&id("agent"), &zone("docs")));
    let config = add(config, &["zones", "agent", "--remove", "public"]);
    assert_eq!(
        config.views().get(&id("agent")).unwrap().zones,
        ViewZones::Some([zone("docs"), zone("src")].into())
    );
    assert!(
        error(config.clone(), &["zones", "agent", "--remove", "public"])
            .contains("does not show zone public")
    );
    assert!(
        error(config, &["zones", "private", "--add", "docs"]).contains("already shows every zone")
    );
}

#[test]
fn remove_drops_a_view() {
    let config = add(with_agent(), &["remove", "agent"]);
    assert!(config.views().get(&id("agent")).is_none());
    assert!(config.views().has_zone(&zone("src")));
}

#[test]
fn domain_validation_refuses_invalid_edits() {
    let config = with_agent();
    assert!(
        error(
            config.clone(),
            &["add", "docs", "--name", "Docs", "--anyone"]
        )
        .contains("anyone readers")
    );
    assert!(error(config.clone(), &["remove", "missing"]).contains("Unknown view missing"));
    assert!(error(config.clone(), &["remove", "private"]).contains("private"));
    assert!(error(config.clone(), &["add-zone", "src"]).contains("already exists"));
    assert!(error(config, &["remove-zone", "src"]).contains("includes unknown zone src"));
}

#[test]
fn removing_a_zone_that_labels_files_is_refused() {
    let mut config = add(
        RepoConfig::with_default_zone(zone("private")),
        &["add-zone", "src"],
    );
    config.files.rules.push(RepoConfigFileRule {
        path: "/src/**".into(),
        zone: zone("src"),
    });
    assert!(error(config.clone(), &["remove-zone", "src"]).contains("relabel"));
    config.files.rules.clear();
    config.files.default = zone("src");
    assert!(error(config, &["remove-zone", "src"]).contains("relabel"));
}

#[test]
fn list_shows_names_and_neutralizes_control_characters() {
    let config = add(
        with_agent(),
        &["add", "docs", "--name", "Do\u{1b}[31mcs", "--zone", "src"],
    );
    assert_eq!(
        view_table(config.views()),
        [
            "ID       NAME       ZONES        READERS",
            "public   Public     public       anyone",
            "private  Private    every zone   assigned members",
            "agent    Agent      public, src  assigned members",
            "docs     Do [31mcs  src          assigned members",
        ]
    );
}
