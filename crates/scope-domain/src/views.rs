use crate::{
    error::DomainError,
    policy::ScopePath,
    repo_control::{is_private_control_path, is_repo_rules_path},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeSet, fmt};

const RESERVED_LEGACY_ADDRESS: &str = "permissioned";
const BUILTIN_OPEN: &str = "public";
const BUILTIN_FULL: &str = "private";

fn parse_identifier(value: &str, kind: &str) -> Result<String, DomainError> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes[0].is_ascii_lowercase()
        || !bytes[1..].iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
        })
    {
        return Err(DomainError::invalid_input(format!(
            "{kind} id must match [a-z][a-z0-9_-]{{0,31}}"
        )));
    }
    Ok(value.into())
}

macro_rules! identifier {
    ($name:ident, $kind:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn parse(value: &str) -> Result<Self, DomainError> {
                parse_identifier(value, $kind).map(Self)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        #[cfg(test)]
        impl $name {
            pub(crate) fn public() -> Self {
                Self(BUILTIN_OPEN.into())
            }

            pub(crate) fn private() -> Self {
                Self(BUILTIN_FULL.into())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl TryFrom<String> for $name {
            type Error = DomainError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(&value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

identifier!(ViewId, "view");
identifier!(ZoneId, "zone");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewDefinition {
    pub id: ViewId,
    pub name: String,
    pub zones: ViewZones,
    pub readers: ViewReaders,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewZones {
    All,
    Some(BTreeSet<ZoneId>),
}

impl Serialize for ViewZones {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => serializer.serialize_str("all"),
            Self::Some(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ViewZones {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Input {
            All(String),
            Some(BTreeSet<ZoneId>),
        }
        match Input::deserialize(deserializer)? {
            Input::All(value) if value == "all" => Ok(Self::All),
            Input::All(_) => Err(serde::de::Error::custom(
                "view zones must be all or an array",
            )),
            Input::Some(ids) => Ok(Self::Some(ids)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewReaders {
    Anyone,
    Assigned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ViewsData", into = "ViewsData")]
pub struct Views {
    zones: Vec<ZoneId>,
    definitions: Vec<ViewDefinition>,
    full: usize,
    anyone: Option<usize>,
    full_only_zone: usize,
    view_zones: Vec<u64>,
    zone_readers: Vec<u64>,
}

#[derive(Serialize, Deserialize)]
struct ViewsData {
    zones: Vec<ZoneId>,
    views: Vec<ViewDefinition>,
}

impl Views {
    pub const MAX_ZONES: usize = 64;
    pub const MAX_VIEWS: usize = 64;

    pub fn builtin() -> Self {
        let public = ZoneId(BUILTIN_OPEN.into());
        Self::indexed(
            vec![public.clone(), ZoneId(BUILTIN_FULL.into())],
            vec![
                ViewDefinition {
                    id: ViewId(BUILTIN_OPEN.into()),
                    name: "Public".into(),
                    zones: ViewZones::Some([public].into()),
                    readers: ViewReaders::Anyone,
                },
                ViewDefinition {
                    id: ViewId(BUILTIN_FULL.into()),
                    name: "Private".into(),
                    zones: ViewZones::All,
                    readers: ViewReaders::Assigned,
                },
            ],
        )
    }

    pub fn with_team() -> Result<Self, DomainError> {
        let mut views = Self::builtin();
        let team = ZoneId("team".into());
        views.zones.push(team.clone());
        views.definitions[views.full].name = "Full".into();
        views.definitions.push(ViewDefinition {
            id: ViewId("team".into()),
            name: "Team".into(),
            zones: ViewZones::Some([ZoneId(BUILTIN_OPEN.into()), team].into()),
            readers: ViewReaders::Assigned,
        });
        Self::new(views.zones, views.definitions)
    }

    pub fn new(zones: Vec<ZoneId>, definitions: Vec<ViewDefinition>) -> Result<Self, DomainError> {
        if zones.is_empty() || zones.len() > Self::MAX_ZONES {
            return Err(DomainError::invalid_input(format!(
                "a repository has between 1 and {} zones",
                Self::MAX_ZONES
            )));
        }
        let zone_ids = zones.iter().collect::<BTreeSet<_>>();
        if zone_ids.len() != zones.len() {
            return Err(DomainError::invalid_input("zone ids must be unique"));
        }
        if definitions.is_empty() || definitions.len() > Self::MAX_VIEWS {
            return Err(DomainError::invalid_input(format!(
                "a repository has between 1 and {} views",
                Self::MAX_VIEWS
            )));
        }
        let ids = definitions
            .iter()
            .map(|definition| &definition.id)
            .collect::<BTreeSet<_>>();
        if ids.len() != definitions.len() {
            return Err(DomainError::invalid_input("view ids must be unique"));
        }
        if ids.iter().any(|id| id.as_str() == RESERVED_LEGACY_ADDRESS) {
            return Err(DomainError::invalid_input(format!(
                "view id {RESERVED_LEGACY_ADDRESS} is reserved"
            )));
        }
        let mut names = BTreeSet::new();
        for definition in &definitions {
            let name = definition.name.trim().to_lowercase();
            if name.is_empty() {
                return Err(DomainError::invalid_input(format!(
                    "view {} needs a name",
                    definition.id
                )));
            }
            if !names.insert(name) {
                return Err(DomainError::invalid_input(format!(
                    "view name {} is used more than once",
                    definition.name.trim()
                )));
            }
        }
        let full = definitions
            .iter()
            .filter(|definition| definition.zones == ViewZones::All)
            .collect::<Vec<_>>();
        let [full] = full.as_slice() else {
            return Err(DomainError::invalid_input(
                "exactly one view must include all zones",
            ));
        };
        if full.readers == ViewReaders::Anyone {
            return Err(DomainError::invalid_input(
                "the full view cannot have anyone readers",
            ));
        }
        if definitions
            .iter()
            .filter(|definition| definition.readers == ViewReaders::Anyone)
            .count()
            > 1
        {
            return Err(DomainError::invalid_input(
                "at most one view may have anyone readers",
            ));
        }
        let mut shared = BTreeSet::new();
        for definition in &definitions {
            if let ViewZones::Some(included) = &definition.zones {
                if let Some(missing) = included.iter().find(|id| !zone_ids.contains(id)) {
                    return Err(DomainError::invalid_input(format!(
                        "view {} includes unknown zone {missing}",
                        definition.id
                    )));
                }
                shared.extend(included);
            }
        }
        if zones.iter().all(|zone| shared.contains(zone)) {
            return Err(DomainError::invalid_input(
                "at least one zone must be readable only by the full view",
            ));
        }
        let (mut ordered, custom): (Vec<_>, Vec<_>) =
            definitions.into_iter().partition(|definition| {
                definition.zones == ViewZones::All || definition.readers == ViewReaders::Anyone
            });
        ordered.sort_by_key(|definition| definition.readers != ViewReaders::Anyone);
        ordered.extend(custom);
        Ok(Self::indexed(zones, ordered))
    }

    fn indexed(zones: Vec<ZoneId>, definitions: Vec<ViewDefinition>) -> Self {
        let all = u64::MAX
            .checked_shr((u64::BITS as usize - zones.len()) as u32)
            .unwrap_or(0);
        let view_zones = definitions
            .iter()
            .map(|definition| match &definition.zones {
                ViewZones::All => all,
                ViewZones::Some(included) => included
                    .iter()
                    .filter_map(|zone| zones.iter().position(|known| known == zone))
                    .fold(0, |mask, index| mask | bit(index)),
            })
            .collect::<Vec<_>>();
        let zone_readers = (0..zones.len())
            .map(|zone| {
                view_zones
                    .iter()
                    .enumerate()
                    .filter(|(_, mask)| *mask & bit(zone) != 0)
                    .fold(0, |readers, (view, _)| readers | bit(view))
            })
            .collect::<Vec<_>>();
        let full = definitions
            .iter()
            .position(|definition| definition.zones == ViewZones::All)
            .unwrap_or_default();
        let anyone = definitions
            .iter()
            .position(|definition| definition.readers == ViewReaders::Anyone);
        let full_only_zone = zone_readers
            .iter()
            .position(|readers| *readers == bit(full))
            .unwrap_or_default();
        Self {
            zones,
            definitions,
            full,
            anyone,
            full_only_zone,
            view_zones,
            zone_readers,
        }
    }

    fn index(&self, id: &ViewId) -> Option<usize> {
        self.definitions
            .iter()
            .position(|definition| &definition.id == id)
    }

    fn zone_index(&self, id: &ZoneId) -> Option<usize> {
        self.zones.iter().position(|zone| zone == id)
    }

    fn zone_mask(&self, view: &ViewId) -> u64 {
        self.index(view).map_or(0, |index| self.view_zones[index])
    }

    pub fn zones(&self) -> &[ZoneId] {
        &self.zones
    }

    pub fn has_zone(&self, id: &ZoneId) -> bool {
        self.zone_index(id).is_some()
    }

    pub fn full_only_zone(&self) -> &ZoneId {
        &self.zones[self.full_only_zone]
    }

    pub(crate) fn rules_zone(&self) -> &ZoneId {
        self.anyone
            .and_then(|anyone| indexes_in(self.view_zones[anyone]).next())
            .map_or_else(|| self.full_only_zone(), |zone| &self.zones[zone])
    }

    pub fn view_zones(&self, view: &ViewId) -> BTreeSet<ZoneId> {
        indexes_in(self.zone_mask(view))
            .map(|index| self.zones[index].clone())
            .collect()
    }

    pub fn reads_zone(&self, view: &ViewId, zone: &ZoneId) -> bool {
        self.zone_index(zone)
            .is_some_and(|zone| self.zone_mask(view) & bit(zone) != 0)
    }

    pub fn shows(&self, view: &ViewId, path: &ScopePath, zone: &ZoneId) -> bool {
        is_repo_rules_path(path)
            || self.is_full(view)
            || (self.reads_zone(view, zone) && !is_private_control_path(path))
    }

    pub fn zone_reader_mask(&self, zone: &ZoneId) -> u64 {
        self.zone_index(zone)
            .map_or(0, |index| self.zone_readers[index])
    }

    pub fn exposed_views_mask(&self, source: &ZoneId, target: &ZoneId) -> u64 {
        self.zone_reader_mask(source) & !self.zone_reader_mask(target)
    }

    pub fn narrows_zone(&self, narrower: &ZoneId, wider: &ZoneId) -> bool {
        narrower == wider || self.exposed_views_mask(narrower, wider) == 0
    }

    pub fn narrow_zone(&self, left: &ZoneId, right: &ZoneId) -> ZoneId {
        if left == right {
            return left.clone();
        }
        match (
            self.narrows_zone(right, left),
            self.narrows_zone(left, right),
        ) {
            (true, false) => right.clone(),
            (false, true) => left.clone(),
            (true, true) | (false, false) => self.full_only_zone().clone(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &ViewDefinition> {
        self.definitions.iter()
    }

    pub fn get(&self, id: &ViewId) -> Option<&ViewDefinition> {
        self.index(id).map(|index| &self.definitions[index])
    }

    pub fn full(&self) -> &ViewId {
        &self.definitions[self.full].id
    }

    pub fn anyone(&self) -> Option<&ViewId> {
        self.anyone.map(|index| &self.definitions[index].id)
    }

    pub fn is_full(&self, id: &ViewId) -> bool {
        self.full() == id
    }

    pub fn is_anyone(&self, id: &ViewId) -> bool {
        self.anyone() == Some(id)
    }

    pub fn view_mask(&self, id: &ViewId) -> u64 {
        self.index(id).map_or(0, bit)
    }

    pub fn views_in_mask(&self, mask: u64) -> Vec<&ViewId> {
        indexes_in(mask)
            .filter_map(|index| self.definitions.get(index))
            .map(|definition| &definition.id)
            .collect()
    }

    pub fn display_name<'a>(&'a self, id: &'a ViewId) -> &'a str {
        self.get(id)
            .map_or(id.as_str(), |definition| definition.name.as_str())
    }

    pub fn may_read_view(&self, reader: &ViewId, target: &ViewId) -> bool {
        if reader == target {
            return true;
        }
        if self.index(reader).is_none() || self.index(target).is_none() || self.is_full(target) {
            return false;
        }
        if self.is_full(reader) || self.is_anyone(target) {
            return true;
        }
        let (reader, target) = (self.zone_mask(reader), self.zone_mask(target));
        target != 0 && target & !reader == 0 && target != reader
    }

    pub fn readable_views(&self, reader: Option<&ViewId>) -> Vec<&ViewId> {
        let Some(reader) = reader else {
            return self.anyone().into_iter().collect();
        };
        self.iter()
            .map(|definition| &definition.id)
            .filter(|target| self.may_read_view(reader, target))
            .collect()
    }
}

fn bit(index: usize) -> u64 {
    1 << index
}

fn indexes_in(mask: u64) -> impl Iterator<Item = usize> {
    (0..u64::BITS as usize).filter(move |index| mask & bit(*index) != 0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewsTransition {
    pub before: Views,
    pub after: Views,
}

impl TryFrom<ViewsData> for Views {
    type Error = DomainError;

    fn try_from(value: ViewsData) -> Result<Self, Self::Error> {
        Self::new(value.zones, value.views)
    }
}

impl From<Views> for ViewsData {
    fn from(value: Views) -> Self {
        Self {
            zones: value.zones,
            views: value.definitions,
        }
    }
}

#[cfg(test)]
#[path = "views_fixtures.rs"]
pub(crate) mod fixtures;

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
