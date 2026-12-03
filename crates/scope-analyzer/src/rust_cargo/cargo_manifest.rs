use super::toml::{self, Table, Value};
use crate::model::EdgeKind;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum DependencyKind {
    Normal,
    Dev,
    Build,
}

impl DependencyKind {
    pub(crate) fn edge_kind(self) -> EdgeKind {
        match self {
            Self::Normal => EdgeKind::Dependency,
            Self::Dev => EdgeKind::DevDependency,
            Self::Build => EdgeKind::BuildDependency,
        }
    }
}

const DEPENDENCY_TABLES: [(&str, DependencyKind); 5] = [
    ("dependencies", DependencyKind::Normal),
    ("dev-dependencies", DependencyKind::Dev),
    ("dev_dependencies", DependencyKind::Dev),
    ("build-dependencies", DependencyKind::Build),
    ("build_dependencies", DependencyKind::Build),
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DependencyLocation {
    Path(String),
    Registry,
    Workspace,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DependencySpec {
    pub(crate) key: String,
    pub(crate) package: Option<String>,
    pub(crate) location: DependencyLocation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TargetSpec {
    pub(crate) name: Option<String>,
    pub(crate) path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BuildScript {
    Auto,
    Disabled,
    Path(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AutoDiscovery {
    pub(crate) lib: bool,
    pub(crate) bins: bool,
    pub(crate) tests: bool,
    pub(crate) benches: bool,
    pub(crate) examples: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PackageSection {
    pub(crate) name: String,
    pub(crate) build: BuildScript,
    pub(crate) auto: AutoDiscovery,
    pub(crate) workspace: Option<String>,
    pub(crate) lib: Option<TargetSpec>,
    pub(crate) bins: Vec<TargetSpec>,
    pub(crate) tests: Vec<TargetSpec>,
    pub(crate) benches: Vec<TargetSpec>,
    pub(crate) examples: Vec<TargetSpec>,
    pub(crate) dependencies: Vec<(DependencyKind, DependencySpec)>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkspaceSection {
    pub(crate) members: Vec<String>,
    pub(crate) exclude: Vec<String>,
    pub(crate) default_members: Vec<String>,
    pub(crate) dependencies: BTreeMap<String, DependencySpec>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CargoManifest {
    pub(crate) package: Option<PackageSection>,
    pub(crate) workspace: Option<WorkspaceSection>,
}

pub(crate) fn parse_manifest(source: &str) -> Result<CargoManifest, String> {
    let root = toml::parse(source)?;
    let workspace = root.get("workspace").map(workspace_section).transpose()?;
    let package = root
        .get("package")
        .or_else(|| root.get("project"))
        .map(|package| package_section(&root, package))
        .transpose()?;
    Ok(CargoManifest { package, workspace })
}

fn workspace_section(value: &Value) -> Result<WorkspaceSection, String> {
    let table = value.as_table().ok_or("[workspace] must be a table")?;
    let mut dependencies = BTreeMap::new();
    if let Some(entries) = table.get("dependencies") {
        let entries = entries
            .as_table()
            .ok_or("[workspace.dependencies] must be a table")?;
        for (key, entry) in entries {
            let spec = dependency_spec(key, entry)?;
            if spec.location == DependencyLocation::Workspace {
                return Err(format!(
                    "workspace dependency {key} cannot inherit from the workspace"
                ));
            }
            dependencies.insert(key.clone(), spec);
        }
    }
    Ok(WorkspaceSection {
        members: string_list(table, "members")?,
        exclude: string_list(table, "exclude")?,
        default_members: string_list(table, "default-members")?,
        dependencies,
    })
}

fn package_section(root: &Table, value: &Value) -> Result<PackageSection, String> {
    let table = value.as_table().ok_or("[package] must be a table")?;
    let name = table
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or("[package] name must be a non-empty string")?
        .to_owned();
    let build = match table.get("build") {
        None | Some(Value::Boolean(true)) => BuildScript::Auto,
        Some(Value::Boolean(false)) => BuildScript::Disabled,
        Some(Value::String(path)) => BuildScript::Path(path.clone()),
        Some(Value::Other(_) | Value::Array(_) | Value::Table(_)) => {
            return Err("[package] build must be a string or boolean".into());
        }
    };
    let auto_flag = |key: &str| table.get(key).and_then(Value::as_bool).unwrap_or(true);
    let workspace = table
        .get("workspace")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or("[package] workspace must be a string")
        })
        .transpose()?;
    Ok(PackageSection {
        name,
        build,
        auto: AutoDiscovery {
            lib: auto_flag("autolib"),
            bins: auto_flag("autobins"),
            tests: auto_flag("autotests"),
            benches: auto_flag("autobenches"),
            examples: auto_flag("autoexamples"),
        },
        workspace,
        lib: root.get("lib").map(target_spec).transpose()?,
        bins: target_list(root, "bin")?,
        tests: target_list(root, "test")?,
        benches: target_list(root, "bench")?,
        examples: target_list(root, "example")?,
        dependencies: package_dependencies(root)?,
    })
}

fn target_spec(value: &Value) -> Result<TargetSpec, String> {
    let table = value.as_table().ok_or("target sections must be tables")?;
    let field = |key: &str| -> Result<Option<String>, String> {
        table
            .get(key)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("target {key} must be a string"))
            })
            .transpose()
    };
    Ok(TargetSpec {
        name: field("name")?,
        path: field("path")?,
    })
}

fn target_list(root: &Table, key: &str) -> Result<Vec<TargetSpec>, String> {
    let Some(value) = root.get(key) else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .ok_or_else(|| format!("[[{key}]] must be an array of tables"))?
        .iter()
        .map(target_spec)
        .collect()
}

fn package_dependencies(root: &Table) -> Result<Vec<(DependencyKind, DependencySpec)>, String> {
    let mut tables = vec![root];
    if let Some(targets) = root.get("target") {
        let targets = targets.as_table().ok_or("[target] must be a table")?;
        for target in targets.values() {
            tables.push(target.as_table().ok_or("[target] entries must be tables")?);
        }
    }
    let mut dependencies = Vec::new();
    for table in tables {
        for (key, kind) in DEPENDENCY_TABLES {
            let Some(entries) = table.get(key) else {
                continue;
            };
            let entries = entries
                .as_table()
                .ok_or_else(|| format!("[{key}] must be a table"))?;
            for (name, entry) in entries {
                dependencies.push((kind, dependency_spec(name, entry)?));
            }
        }
    }
    Ok(dependencies)
}

fn dependency_spec(key: &str, value: &Value) -> Result<DependencySpec, String> {
    let table = match value {
        Value::String(_) => {
            return Ok(DependencySpec {
                key: key.to_owned(),
                package: None,
                location: DependencyLocation::Registry,
            });
        }
        Value::Table(table) => table,
        Value::Boolean(_) | Value::Other(_) | Value::Array(_) => {
            return Err(format!("dependency {key} must be a string or table"));
        }
    };
    let string_field = |field: &str| -> Result<Option<String>, String> {
        table
            .get(field)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("dependency {key} {field} must be a string"))
            })
            .transpose()
    };
    let package = string_field("package")?;
    let location = if table.get("workspace").and_then(Value::as_bool) == Some(true) {
        if package.is_some() || table.contains_key("path") {
            return Err(format!(
                "dependency {key} cannot combine workspace = true with package or path"
            ));
        }
        DependencyLocation::Workspace
    } else if let Some(path) = string_field("path")? {
        DependencyLocation::Path(path)
    } else {
        DependencyLocation::Registry
    };
    Ok(DependencySpec {
        key: key.to_owned(),
        package,
        location,
    })
}

fn string_list(table: &Table, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .ok_or_else(|| format!("workspace {key} must be an array"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("workspace {key} entries must be strings"))
        })
        .collect()
}
