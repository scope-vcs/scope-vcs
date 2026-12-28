use crate::repetitive_diff::repetitive_hunks;
use imara_diff::{Algorithm, Diff, InternedInput};

pub const UNIFIED_DIFF_CONTEXT_LINES: u32 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextMetrics {
    pub bytes: u64,
    pub lines: u64,
    pub max_line_bytes: u64,
}

pub fn text_metrics(text: &str) -> TextMetrics {
    let mut metrics = TextMetrics {
        bytes: text.len() as u64,
        ..TextMetrics::default()
    };
    for line in text.split_inclusive('\n') {
        metrics.lines += 1;
        let length = line.strip_suffix('\n').unwrap_or(line).len() as u64;
        metrics.max_line_bytes = metrics.max_line_bytes.max(length);
    }
    metrics
}

pub fn unified_diff(path: &str, old: Option<&str>, new: Option<&str>, context: u32) -> String {
    let before = old.unwrap_or_default();
    let after = new.unwrap_or_default();
    let mut patch = String::with_capacity(256);
    let name = path.trim_start_matches('/');
    let side = |present: bool, prefix: &str| {
        if present {
            quoted_path(&format!("{prefix}{name}"))
        } else {
            "/dev/null".to_string()
        }
    };
    patch.push_str(&format!(
        "--- {}\n+++ {}\n",
        side(old.is_some(), "a/"),
        side(new.is_some(), "b/")
    ));

    let input = InternedInput::new(before, after);
    let hunks = repetitive_hunks(&input.before, &input.after, input.interner.num_tokens())
        .unwrap_or_else(|| {
            let mut diff = Diff::compute(Algorithm::Myers, &input);
            diff.postprocess_lines(&input);
            diff.hunks().collect()
        });
    let old_lines = input.before.len() as u32;
    let line = |tokens: &[imara_diff::Token], index: u32| input.interner[tokens[index as usize]];

    let mut group_start = 0;
    while group_start < hunks.len() {
        let mut group_end = group_start + 1;
        while group_end < hunks.len()
            && hunks[group_end].before.start - hunks[group_end - 1].before.end
                <= context.saturating_mul(2).saturating_add(1)
        {
            group_end += 1;
        }
        let first = &hunks[group_start];
        let last = &hunks[group_end - 1];
        let leading = context_without_hiding_one_line(first.before.start, context);
        let trailing = context_without_hiding_one_line(old_lines - last.before.end, context);
        let old_start = first.before.start - leading;
        let new_start = first.after.start - leading;
        let old_len = last.before.end + trailing - old_start;
        let new_len = last.after.end + trailing - new_start;
        patch.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            header_start(old_start, old_len),
            old_len,
            header_start(new_start, new_len),
            new_len
        ));

        let mut cursor = old_start;
        for hunk in &hunks[group_start..group_end] {
            for index in cursor..hunk.before.start {
                push_line(&mut patch, ' ', line(&input.before, index));
            }
            for index in hunk.before.clone() {
                push_line(&mut patch, '-', line(&input.before, index));
            }
            for index in hunk.after.clone() {
                push_line(&mut patch, '+', line(&input.after, index));
            }
            cursor = hunk.before.end;
        }
        for index in cursor..last.before.end + trailing {
            push_line(&mut patch, ' ', line(&input.before, index));
        }
        group_start = group_end;
    }
    patch
}

fn context_without_hiding_one_line(unchanged: u32, context: u32) -> u32 {
    if unchanged <= context.saturating_add(1) {
        unchanged
    } else {
        context
    }
}

fn header_start(start: u32, len: u32) -> u32 {
    if len == 0 { start } else { start + 1 }
}

fn push_line(patch: &mut String, marker: char, line: &str) {
    patch.push(marker);
    patch.push_str(line);
    if !line.ends_with('\n') {
        patch.push_str("\n\\ No newline at end of file\n");
    }
}

fn quoted_path(path: &str) -> String {
    let needs_quotes = path
        .chars()
        .any(|character| character.is_control() || matches!(character, '"' | '\\'));
    if !needs_quotes {
        return path.to_string();
    }
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('"');
    for character in path.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            control if control.is_control() => {
                let mut bytes = [0; 4];
                for byte in control.encode_utf8(&mut bytes).bytes() {
                    quoted.push_str(&format!("\\{byte:03o}"));
                }
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(old: Option<&str>, new: Option<&str>) -> String {
        unified_diff("src/a.ts", old, new, UNIFIED_DIFF_CONTEXT_LINES)
    }

    fn numbered(range: std::ops::Range<u32>) -> String {
        range.map(|line| format!("line {line}\n")).collect()
    }

    #[test]
    fn modified_files_group_nearby_changes_with_four_context_lines() {
        let old = numbered(1..41);
        let new = old
            .replace("line 5\n", "line five\n")
            .replace("line 12\n", "line twelve\n")
            .replace("line 30\n", "line thirty\n");
        let expected = "--- a/src/a.ts\n+++ b/src/a.ts\n\
            @@ -1,16 +1,16 @@\n line 1\n line 2\n line 3\n line 4\n-line 5\n+line five\n line 6\n line 7\n line 8\n line 9\n line 10\n line 11\n-line 12\n+line twelve\n line 13\n line 14\n line 15\n line 16\n\
            @@ -26,9 +26,9 @@\n line 26\n line 27\n line 28\n line 29\n-line 30\n+line thirty\n line 31\n line 32\n line 33\n line 34\n";
        assert_eq!(patch(Some(&old), Some(&new)), expected);
    }

    #[test]
    fn a_single_unchanged_line_is_shown_instead_of_hidden() {
        let old = numbered(1..32);
        let changed = |lines: &[u32]| {
            lines.iter().fold(old.clone(), |text, line| {
                text.replace(&format!("line {line}\n"), &format!("changed {line}\n"))
            })
        };
        let headers = |lines: &[u32]| {
            patch(Some(&old), Some(&changed(lines)))
                .lines()
                .filter(|line| line.starts_with("@@"))
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(headers(&[6, 16, 26]), ["@@ -1,31 +1,31 @@"]);
        assert_eq!(
            headers(&[7, 18, 25]),
            ["@@ -3,9 +3,9 @@", "@@ -14,16 +14,16 @@"]
        );
        let shown = patch(Some(&old), Some(&changed(&[6, 16, 26])));
        for line in [1, 11, 21, 31] {
            assert!(shown.contains(&format!("\n line {line}\n")), "{shown}");
        }
    }

    #[test]
    fn added_and_deleted_files_use_dev_null_and_zero_starts() {
        assert_eq!(
            patch(None, Some("a\nb\n")),
            "--- /dev/null\n+++ b/src/a.ts\n@@ -0,0 +1,2 @@\n+a\n+b\n"
        );
        assert_eq!(
            patch(Some("a\n"), None),
            "--- a/src/a.ts\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-a\n"
        );
    }

    #[test]
    fn empty_and_unchanged_files_have_no_hunks() {
        assert_eq!(
            patch(Some(""), Some("")),
            "--- a/src/a.ts\n+++ b/src/a.ts\n"
        );
        assert_eq!(patch(None, Some("")), "--- /dev/null\n+++ b/src/a.ts\n");
        assert_eq!(
            patch(Some("same\n"), Some("same\n")),
            "--- a/src/a.ts\n+++ b/src/a.ts\n"
        );
    }

    #[test]
    fn missing_final_newlines_are_marked() {
        assert_eq!(
            patch(Some("a\nb"), Some("a\nb\n")),
            "--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"
        );
        assert_eq!(
            patch(Some("a\nb\nc"), Some("a\nB\nc")),
            "--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn unusual_paths_are_quoted() {
        assert!(
            unified_diff("/dir/a\tb\"c", Some(""), Some("x\n"), 4)
                .starts_with("--- \"a/dir/a\\tb\\\"c\"\n+++ \"b/dir/a\\tb\\\"c\"\n")
        );
    }

    #[test]
    fn metrics_count_utf8_bytes_lines_and_the_longest_line() {
        assert_eq!(
            text_metrics("a😀\nβ"),
            TextMetrics {
                bytes: 8,
                lines: 2,
                max_line_bytes: 5
            }
        );
        assert_eq!(text_metrics(""), TextMetrics::default());
        assert_eq!(
            text_metrics("a\n\n"),
            TextMetrics {
                bytes: 3,
                lines: 2,
                max_line_bytes: 1
            }
        );
    }
}
