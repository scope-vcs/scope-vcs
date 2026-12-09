use crate::display::terminal_text;
use scope_api_contract::{CommitFileResponse, FileLineChangesResponse, RequestDiffStatResponse};

pub(super) fn queue_label(stat: &RequestDiffStatResponse) -> String {
    if stat.additions == 0 && stat.deletions == 0 && stat.changed_files > 0 {
        return files_label(stat.changed_files);
    }
    format!(
        "+{} -{}",
        abbreviated(stat.additions),
        abbreviated(stat.deletions)
    )
}

pub(super) fn detail_line(stat: &RequestDiffStatResponse) -> String {
    format!(
        "  changes: +{} -{} across {}",
        stat.additions,
        stat.deletions,
        files_label(stat.changed_files)
    )
}

fn files_label(count: u64) -> String {
    if count == 1 {
        "1 file".to_string()
    } else {
        format!("{count} files")
    }
}

fn abbreviated(count: u64) -> String {
    let (unit, suffix) = match count {
        0..1_000 => return count.to_string(),
        1_000..1_000_000 => (1_000, 'k'),
        _ => (1_000_000, 'm'),
    };
    let tenths = count / (unit / 10);
    match tenths % 10 {
        0 => format!("{}{suffix}", tenths / 10),
        fraction => format!("{}.{fraction}{suffix}", tenths / 10),
    }
}

pub(super) struct DiffStat {
    additions: u64,
    deletions: u64,
    changed_files: usize,
    path_width: usize,
}

impl DiffStat {
    pub(super) fn new<'a>(files: impl IntoIterator<Item = &'a CommitFileResponse>) -> Self {
        let mut stat = Self {
            additions: 0,
            deletions: 0,
            changed_files: 0,
            path_width: 0,
        };
        for file in files {
            stat.changed_files += 1;
            stat.path_width = stat.path_width.max(file_label(file).chars().count());
            if let FileLineChangesResponse::Text {
                additions,
                deletions,
            } = file.lines
            {
                stat.additions += additions;
                stat.deletions += deletions;
            }
        }
        stat
    }

    pub(super) fn row(&self, file: &CommitFileResponse) -> String {
        let counts = match file.lines {
            FileLineChangesResponse::Text {
                additions,
                deletions,
            } => format!(
                "{:>addition_width$} {:>deletion_width$}",
                format!("+{additions}"),
                format!("-{deletions}"),
                addition_width = self.additions.to_string().len() + 1,
                deletion_width = self.deletions.to_string().len() + 1,
            ),
            FileLineChangesResponse::Binary => "binary".to_string(),
        };
        format!(
            " {:<width$} | {counts}",
            file_label(file),
            width = self.path_width
        )
    }

    pub(super) fn summary(&self) -> Option<String> {
        (self.changed_files > 0).then(|| {
            format!(
                " {} changed, +{} -{}",
                files_label(self.changed_files as u64),
                self.additions,
                self.deletions
            )
        })
    }
}

fn file_label(file: &CommitFileResponse) -> String {
    match &file.old_path {
        Some(old_path) => format!(
            "{} => {}",
            terminal_text(old_path),
            terminal_text(&file.path)
        ),
        None => terminal_text(&file.path),
    }
}
