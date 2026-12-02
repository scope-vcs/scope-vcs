use crate::{
    error::DomainError,
    policy::ScopePath,
    repo_control::{is_private_control_path, is_repo_rules_path},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeSet, fmt};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ViewId(String);

const RESERVED_LEGACY_ADDRESS: &str = "permissioned";
const BUILTIN_OPEN_VIEW: &str = "public";
const BUILTIN_FULL_VIEW: &str = "private";

impl ViewId {
    pub fn parse(value: &str) -> Result<Self, DomainError> {
        let bytes = value.as_bytes();
        if bytes.is_empty()
            || bytes.len() > 32
            || !bytes[0].is_ascii_lowercase()
            || !bytes[1..].iter().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
            })
        {
            return Err(DomainError::invalid_input(
                "view id must match [a-z][a-z0-9_-]{0,31}",
            ));
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
impl ViewId {
    pub(crate) fn public() -> Self {
        Self(BUILTIN_OPEN_VIEW.into())
    }

    pub(crate) fn private() -> Self {
        Self(BUILTIN_FULL_VIEW.into())
    }
}

impl fmt::Display for ViewId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ViewId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl TryFrom<String> for ViewId {
    type Error = DomainError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ViewId> for String {
    fn from(value: ViewId) -> Self {
        value.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewDefinition {
    pub id: ViewId,
    pub name: String,
    pub includes: ViewIncludes,
    pub readers: ViewReaders,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewIncludes {
    All,
    Some(BTreeSet<ViewId>),
}

impl Serialize for ViewIncludes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => serializer.serialize_str("all"),
            Self::Some(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ViewIncludes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Input {
            All(String),
            Some(BTreeSet<ViewId>),
        }
        match Input::deserialize(deserializer)? {
            Input::All(value) if value == "all" => Ok(Self::All),
            Input::All(_) => Err(serde::de::Error::custom(
                "view includes must be all or an array",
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
#[serde(try_from = "Vec<ViewDefinition>", into = "Vec<ViewDefinition>")]
pub struct Views {
    definitions: Vec<ViewDefinition>,
    full: usize,
    anyone: Option<usize>,
    included_labels: Vec<u16>,
    readers_by_label: Vec<u16>,
}

impl Views {
    pub fn builtin() -> Self {
        Self::indexed(vec![
            ViewDefinition {
                id: ViewId(BUILTIN_OPEN_VIEW.into()),
                name: "Public".into(),
                includes: ViewIncludes::Some(BTreeSet::new()),
                readers: ViewReaders::Anyone,
            },
            ViewDefinition {
                id: ViewId(BUILTIN_FULL_VIEW.into()),
                name: "Private".into(),
                includes: ViewIncludes::All,
                readers: ViewReaders::Assigned,
            },
        ])
    }

    pub const MAX_VIEWS: usize = 16;

    pub fn new(definitions: Vec<ViewDefinition>) -> Result<Self, DomainError> {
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
            .filter(|definition| definition.includes == ViewIncludes::All)
            .collect::<Vec<_>>();
        let [full] = full.as_slice() else {
            return Err(DomainError::invalid_input(
                "exactly one view must include all labels",
            ));
        };
        if full.readers == ViewReaders::Anyone {
            return Err(DomainError::invalid_input(
                "the full view cannot have anyone readers",
            ));
        }
        let full = full.id.clone();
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
        for definition in &definitions {
            if let ViewIncludes::Some(included) = &definition.includes {
                if let Some(missing) = included.iter().find(|id| !ids.contains(id)) {
                    return Err(DomainError::invalid_input(format!(
                        "view {} includes unknown view {missing}",
                        definition.id
                    )));
                }
                if included.contains(&full) {
                    return Err(DomainError::invalid_input(format!(
                        "view {} cannot include the full view",
                        definition.id
                    )));
                }
            }
        }
        let (mut ordered, custom): (Vec<_>, Vec<_>) =
            definitions.into_iter().partition(|definition| {
                definition.includes == ViewIncludes::All
                    || definition.readers == ViewReaders::Anyone
            });
        ordered.sort_by_key(|definition| definition.readers != ViewReaders::Anyone);
        ordered.extend(custom);
        Ok(Self::indexed(ordered))
    }

    pub fn validate_acyclic(&self) -> Result<(), DomainError> {
        match include_cycle(&self.definitions) {
            Some(cycle) => Err(DomainError::invalid_input(format!(
                "view {cycle} includes itself"
            ))),
            None => Ok(()),
        }
    }

    fn indexed(definitions: Vec<ViewDefinition>) -> Self {
        let position = |id: &ViewId| {
            definitions
                .iter()
                .position(|definition| &definition.id == id)
        };
        let full = definitions
            .iter()
            .position(|definition| definition.includes == ViewIncludes::All)
            .unwrap_or_default();
        let anyone = definitions
            .iter()
            .position(|definition| definition.readers == ViewReaders::Anyone);
        let all = u16::MAX >> (u16::BITS as usize - definitions.len());
        let mut included_labels = definitions
            .iter()
            .enumerate()
            .map(|(index, definition)| match &definition.includes {
                ViewIncludes::All => all,
                ViewIncludes::Some(included) => included
                    .iter()
                    .filter_map(position)
                    .fold(bit(index), |mask, index| mask | bit(index)),
            })
            .collect::<Vec<_>>();
        loop {
            let closed = included_labels
                .iter()
                .map(|mask| {
                    views_in(*mask)
                        .map(|index| included_labels[index])
                        .fold(*mask, |closed, included| closed | included)
                })
                .collect::<Vec<_>>();
            if closed == included_labels {
                break;
            }
            included_labels = closed;
        }
        let readers_by_label = (0..definitions.len())
            .map(|label| {
                included_labels
                    .iter()
                    .enumerate()
                    .filter(|(_, mask)| *mask & bit(label) != 0)
                    .fold(0, |readers, (view, _)| readers | bit(view))
            })
            .collect();
        Self {
            definitions,
            full,
            anyone,
            included_labels,
            readers_by_label,
        }
    }

    fn index(&self, id: &ViewId) -> Option<usize> {
        self.definitions
            .iter()
            .position(|definition| &definition.id == id)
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

    pub fn view_mask(&self, id: &ViewId) -> u16 {
        self.index(id).map_or(0, bit)
    }

    fn label_mask(&self, view: &ViewId) -> u16 {
        self.index(view)
            .map_or(0, |index| self.included_labels[index])
    }

    pub fn reader_mask(&self, label: &ViewId) -> u16 {
        self.index(label)
            .map_or(0, |index| self.readers_by_label[index])
    }

    pub fn exposed_views_mask(&self, source_label: &ViewId, target_label: &ViewId) -> u16 {
        self.reader_mask(source_label) & !self.reader_mask(target_label)
    }

    pub fn views_in_mask(&self, mask: u16) -> Vec<&ViewId> {
        views_in(mask)
            .filter_map(|index| self.definitions.get(index))
            .map(|definition| &definition.id)
            .collect()
    }

    pub fn narrows(&self, narrower: &ViewId, wider: &ViewId) -> bool {
        narrower == wider || self.reader_mask(narrower) & !self.reader_mask(wider) == 0
    }

    pub fn narrow_view(&self, left: &ViewId, right: &ViewId) -> ViewId {
        if left == right {
            return left.clone();
        }
        match (self.narrows(right, left), self.narrows(left, right)) {
            (true, false) => right.clone(),
            (false, true) => left.clone(),
            (true, true) | (false, false) => self.full().clone(),
        }
    }

    pub fn labels(&self, view: &ViewId) -> BTreeSet<ViewId> {
        let mut labels = self
            .views_in_mask(self.label_mask(view))
            .into_iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        labels.insert(view.clone());
        labels
    }

    pub fn shows(&self, view: &ViewId, path: &ScopePath, label: &ViewId) -> bool {
        is_repo_rules_path(path)
            || self.is_full(view)
            || (self.may_read(view, label) && !is_private_control_path(path))
    }

    pub fn may_read(&self, reader: &ViewId, target: &ViewId) -> bool {
        reader == target
            || self
                .index(target)
                .is_some_and(|target| self.label_mask(reader) & bit(target) != 0)
    }

    pub fn readable_by(&self, reader: Option<&ViewId>) -> Vec<&ViewId> {
        let Some(reader) = reader else {
            return self.anyone().into_iter().collect();
        };
        self.views_in_mask(self.label_mask(reader))
    }

    pub fn display_name<'a>(&'a self, id: &'a ViewId) -> &'a str {
        self.get(id)
            .map_or(id.as_str(), |definition| definition.name.as_str())
    }
}

fn bit(index: usize) -> u16 {
    1 << index
}

fn views_in(mask: u16) -> impl Iterator<Item = usize> {
    (0..u16::BITS as usize).filter(move |index| mask & bit(*index) != 0)
}

fn include_cycle(definitions: &[ViewDefinition]) -> Option<&ViewId> {
    fn visits_cycle<'a>(
        definitions: &'a [ViewDefinition],
        id: &'a ViewId,
        path: &mut Vec<&'a ViewId>,
        done: &mut BTreeSet<&'a ViewId>,
    ) -> Option<&'a ViewId> {
        if path.contains(&id) {
            return Some(id);
        }
        if done.contains(id) {
            return None;
        }
        path.push(id);
        if let Some(ViewIncludes::Some(included)) = definitions
            .iter()
            .find(|definition| &definition.id == id)
            .map(|definition| &definition.includes)
        {
            for next in included {
                if let Some(cycle) = visits_cycle(definitions, next, path, done) {
                    return Some(cycle);
                }
            }
        }
        path.pop();
        done.insert(id);
        None
    }
    let mut done = BTreeSet::new();
    definitions.iter().find_map(|definition| {
        visits_cycle(definitions, &definition.id, &mut Vec::new(), &mut done)
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewsTransition {
    pub before: Views,
    pub after: Views,
}

impl TryFrom<Vec<ViewDefinition>> for Views {
    type Error = DomainError;

    fn try_from(value: Vec<ViewDefinition>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Views> for Vec<ViewDefinition> {
    fn from(value: Views) -> Self {
        value.definitions
    }
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
