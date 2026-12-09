use scope_domain::{
    policy::{LabelRule, ScopePath},
    views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId},
};

pub(crate) fn public() -> ViewId {
    ViewId::parse("public").unwrap()
}

pub(crate) fn private() -> ViewId {
    ViewId::parse("private").unwrap()
}

pub(crate) fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

pub(crate) fn public_zone() -> ZoneId {
    zone("public")
}

pub(crate) fn private_zone() -> ZoneId {
    zone("private")
}

pub(crate) fn assigned_view(id: &str, name: &str, zones: &[&str]) -> ViewDefinition {
    ViewDefinition {
        id: ViewId::parse(id).unwrap(),
        name: name.into(),
        zones: ViewZones::Some(zones.iter().map(|id| zone(id)).collect()),
        readers: ViewReaders::Assigned,
    }
}

pub(crate) fn builtin_views_with(zones: &[&str], custom: Vec<ViewDefinition>) -> Views {
    Views::new(
        zones.iter().map(|id| zone(id)).collect(),
        Views::builtin().iter().cloned().chain(custom).collect(),
    )
    .unwrap()
}

pub(crate) fn public_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        zone: public_zone(),
    }
}

pub(crate) fn private_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        zone: private_zone(),
    }
}
