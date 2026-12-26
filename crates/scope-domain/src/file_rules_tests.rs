use super::*;
use crate::{
    repo_config::{
        RepoConfig, exact_pattern_matches_path,
        fixtures::{file_rules, with_rules, with_views, zoned_config},
        is_at_or_below,
    },
    repo_control::{is_private_control_path, is_repo_rules_path},
    views::{ViewId, Views, ZoneId, fixtures::zone},
};
use std::collections::HashSet;

mod every_rule {
    use super::*;

    fn active(config: &RepoConfig, skipped_rule: Option<usize>) -> Vec<&RepoConfigFileRule> {
        let mut seen = HashSet::new();
        let mut active = Vec::new();
        for (index, rule) in config.files.rules.iter().enumerate().rev() {
            if skipped_rule != Some(index) && seen.insert(rule.path.as_str()) {
                active.push(rule);
            }
        }
        active.reverse();
        active
    }

    fn caseless_specificity(pattern: &str, caseless_path: &str) -> Option<usize> {
        let caseless_base = caseless_normalized(pattern_base_path(pattern));
        let matches = if pattern.ends_with("/**") {
            is_at_or_below(caseless_path, &caseless_base)
        } else {
            caseless_path == caseless_base
        };
        matches.then_some(caseless_base.len())
    }

    fn resolve<'a>(
        config: &'a RepoConfig,
        path: &str,
        active_rules: &[&'a RepoConfigFileRule],
    ) -> (ZoneId, Option<&'a RepoConfigFileRule>) {
        let views = config.views();
        let mut exact_match: Option<(usize, &'a RepoConfigFileRule)> = None;
        for rule in active_rules {
            if exact_pattern_matches_path(&rule.path, path) {
                let specificity = caseless_normalized(pattern_base_path(&rule.path)).len();
                if exact_match.is_none_or(|(best, _)| specificity >= best) {
                    exact_match = Some((specificity, *rule));
                }
            }
        }
        let exact_specificity = exact_match.map_or(0, |(specificity, _)| specificity);
        let exact_zone = exact_match.map_or_else(
            || config.files.default.clone(),
            |(_, rule)| rule.zone.clone(),
        );

        let caseless_path = caseless_normalized(path);
        let mut cross_spelling_matches = Vec::new();
        let mut selected_zone = exact_zone.clone();
        for rule in active_rules {
            if views.narrows_zone(&exact_zone, &rule.zone)
                || exact_pattern_matches_path(&rule.path, path)
            {
                continue;
            }
            let Some(specificity) = caseless_specificity(&rule.path, &caseless_path) else {
                continue;
            };
            if specificity <= exact_specificity {
                continue;
            }
            selected_zone = views.narrow_zone(&selected_zone, &rule.zone);
            cross_spelling_matches.push((specificity, *rule));
        }
        let selected_rule = if selected_zone == exact_zone {
            exact_match.map(|(_, rule)| rule)
        } else {
            cross_spelling_matches
                .into_iter()
                .filter(|(_, rule)| rule.zone == selected_zone)
                .max_by_key(|(specificity, _)| *specificity)
                .map(|(_, rule)| rule)
        };
        (selected_zone, selected_rule)
    }

    pub(super) fn label<'a>(
        config: &'a RepoConfig,
        path: &ScopePath,
        skipped_rule: Option<usize>,
    ) -> (ZoneId, Option<&'a RepoConfigFileRule>) {
        if is_repo_rules_path(path) {
            return (config.views().rules_zone().clone(), None);
        }
        if is_private_control_path(path) {
            return (config.views().full_only_zone().clone(), None);
        }
        resolve(config, path.as_str(), &active(config, skipped_rule))
    }

    pub(super) fn hides_descendant(config: &RepoConfig, view: &ViewId, path: &ScopePath) -> bool {
        let views = config.views();
        if views.is_full(view) {
            return false;
        }
        let active_rules = active(config, None);
        let recursive_rules = active_rules
            .iter()
            .copied()
            .filter(|rule| rule.path.ends_with("/**"))
            .collect::<Vec<_>>();
        if !views.reads_zone(view, &resolve(config, path.as_str(), &recursive_rules).0) {
            return true;
        }
        let prefix = format!("{}/", caseless_normalized(path.as_str()));
        active_rules.iter().any(|rule| {
            !views.reads_zone(view, &rule.zone)
                && ScopePath::parse(pattern_base_path(&rule.path))
                    .is_ok_and(|base| caseless_normalized(base.as_str()).starts_with(&prefix))
        })
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn pick<'a, T: ?Sized>(&mut self, choices: &[&'a T]) -> &'a T {
        choices[self.below(choices.len())]
    }

    fn path(&mut self) -> String {
        const NAMES: [&str; 20] = [
            "a",
            "A",
            "a-b",
            "a.b",
            "docs",
            "Docs",
            "DOCS",
            "caf\u{e9}",
            "cafe\u{301}",
            "CAF\u{c9}",
            "stra\u{df}e",
            "STRASSE",
            "\u{3c3}\u{3c2}",
            "\u{3a3}\u{3a3}",
            "\u{130}",
            "i\u{307}",
            "\u{301}x",
            "\u{212a}",
            "k",
            "**",
        ];
        if self.below(40) == 0 {
            return self
                .pick(&["/.scope", "/.scope/RULES.md", "/.Scope/x"])
                .into();
        }
        (0..=self.below(4))
            .map(|_| format!("/{}", self.pick(&NAMES)))
            .collect()
    }

    fn pattern(&mut self) -> String {
        let path = self.path();
        match self.below(40) {
            0 => format!("{path}/"),
            1 => format!("{path}//**"),
            2 => format!("/{path}"),
            3 => format!("{path}/./a"),
            4 => "/**".into(),
            5 => "/".into(),
            6 => path[1..].into(),
            7..20 => path,
            _ => format!("{path}/**"),
        }
    }

    fn rule(&mut self, views: &Views, earlier: &[RepoConfigFileRule]) -> RepoConfigFileRule {
        let path = if earlier.is_empty() || self.below(2) == 0 {
            self.pattern()
        } else {
            let path = &earlier[self.below(earlier.len())].path;
            match (self.below(3), path.strip_suffix("/**")) {
                (0, _) => path.clone(),
                (1, Some(base)) => base.into(),
                (1, None) => format!("{path}/**"),
                _ => path.to_uppercase(),
            }
        };
        RepoConfigFileRule {
            path,
            zone: views.zones()[self.below(views.zones().len())].clone(),
        }
    }
}

fn assert_same_answers(config: &RepoConfig, path: &ScopePath) {
    let rules = &config.files.rules;
    let context = || format!("{path:?} under {:?}", config.files);
    let (zone, rule) = config.resolve_path_label(path, None);
    let (expected_zone, expected_rule) = every_rule::label(config, path, None);
    assert_eq!(zone, expected_zone, "{}", context());
    assert_eq!(
        rule.map(std::ptr::from_ref),
        expected_rule.map(std::ptr::from_ref),
        "{}",
        context()
    );
    for skipped in 0..rules.len() {
        assert_eq!(
            config.label_for_path_skipping_rule(path, Some(skipped)),
            every_rule::label(config, path, Some(skipped)).0,
            "without rule {skipped}: {}",
            context()
        );
    }
    for view in config.views().iter().map(|definition| &definition.id) {
        assert_eq!(
            config.view_hides_descendant(view, path),
            every_rule::hides_descendant(config, view, path),
            "{view}: {}",
            context()
        );
    }
}

#[test]
fn indexed_rules_answer_like_reading_every_rule() {
    let mut random = Random(0x5c09_e7c5);
    let views = [
        Views::builtin(),
        zoned_config(
            &["public", "partner", "press", "internal"],
            &[
                ("partner", &["public", "partner"]),
                ("press", &["public", "press"]),
                ("staff", &["public", "partner", "press"]),
            ],
            "public",
            &[],
        )
        .views,
    ];
    for _ in 0..100 {
        let views = &views[random.below(views.len())];
        let default = views.zones()[random.below(views.zones().len())].clone();
        let mut config = with_views(views.clone(), default.as_str(), &[]);
        for _ in 0..random.below(10) {
            let rule = random.rule(views, &config.files.rules);
            config.files.rules.push(rule);
        }
        for _ in 0..3 {
            let mut paths = (0..6).map(|_| random.path()).collect::<Vec<_>>();
            for rule in &config.files.rules {
                let base = pattern_base_path(&rule.path);
                paths.extend([base.to_uppercase(), format!("{base}/a")]);
                paths.extend(base.rmatch_indices('/').map(|(end, _)| base[..end].into()));
            }
            for path in paths {
                if let Ok(path) = ScopePath::parse(path) {
                    assert_same_answers(&config, &path);
                }
            }
            let count = config.files.rules.len();
            let rule = random.rule(views, &config.files.rules);
            match random.below(4) {
                0 if count > 0 => {
                    config.files.rules.remove(random.below(count));
                }
                1 if count > 0 => config.files.rules[random.below(count)] = rule,
                2 => config.files.rules.reverse(),
                _ => config.files.rules.push(rule),
            }
        }
    }
}

#[test]
fn rules_are_indexed_once_until_they_change() {
    let mut config = with_rules("public", &[("/docs/**", "private")]);
    let docs = ScopePath::parse("/docs/a.md").unwrap();
    assert_eq!(config.label_for_path(&docs), zone("private"));
    let built = config.files.rules.index.get().unwrap().clone();

    let copy = config.clone();
    for path in ["/docs/b.md", "/src/lib.rs"] {
        config.label_for_path(&ScopePath::parse(path).unwrap());
        config.view_hides_descendant(&ViewId::public(), &docs);
        copy.label_for_path(&ScopePath::parse(path).unwrap());
    }
    assert!(Arc::ptr_eq(&built, config.files.rules.index.get().unwrap()));
    assert!(Arc::ptr_eq(&built, copy.files.rules.index.get().unwrap()));

    config
        .files
        .rules
        .extend(file_rules(&[("/docs/a.md", "public")]));
    assert_eq!(config.label_for_path(&docs), zone("public"));
    assert_eq!(copy.label_for_path(&docs), zone("private"));
}
