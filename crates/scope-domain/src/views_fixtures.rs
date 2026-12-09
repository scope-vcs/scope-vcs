use super::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId};

pub(crate) fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

pub(crate) fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

pub(crate) fn assigned(id: &str, zones: &[&str]) -> ViewDefinition {
    ViewDefinition {
        id: view(id),
        name: id.into(),
        zones: ViewZones::Some(zones.iter().map(|id| zone(id)).collect()),
        readers: ViewReaders::Assigned,
    }
}

pub(crate) fn builtin_with(zones: &[&str], custom: Vec<ViewDefinition>) -> Views {
    Views::new(
        zones.iter().map(|id| zone(id)).collect(),
        Views::builtin().iter().cloned().chain(custom).collect(),
    )
    .unwrap()
}
