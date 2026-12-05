use regex::Regex;

/// Which entry type a filename rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterRange {
    File,
    Directory,
    All,
}

/// Whether matching a rule means "keep" or "drop".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    Include,
    Exclude,
}

/// A single filename filter rule, mirroring the Python `Filter` dataclass.
#[derive(Debug, Clone)]
pub struct FilenameFilter {
    pub pattern: Regex,
    pub kind: FilterKind,
    pub range: FilterRange,
    pub ignore_case: bool,
    pub exact_match: bool,
    /// When a work yields nothing downloadable, this rule is relaxed to
    /// `disable_order + 1` so a fallback set can still be downloaded.
    pub disable_when_nothing_to_download: bool,
    pub disable_order: u32,
}

impl FilenameFilter {
    /// Build a rule from its raw config parts, compiling the pattern.
    pub fn new(
        regex: &str,
        kind: FilterKind,
        range: FilterRange,
        ignore_case: bool,
        exact_match: bool,
        disable_when_nothing_to_download: bool,
        disable_order: u32,
    ) -> Result<Self, regex::Error> {
        let pattern = if ignore_case {
            Regex::new(&format!("(?i:{regex})"))?
        } else {
            Regex::new(regex)?
        };
        Ok(Self {
            pattern,
            kind,
            range,
            ignore_case,
            exact_match,
            disable_when_nothing_to_download,
            disable_order,
        })
    }

    fn applies_to(&self, is_directory: bool) -> bool {
        match self.range {
            FilterRange::All => true,
            FilterRange::File => !is_directory,
            FilterRange::Directory => is_directory,
        }
    }

    fn matches(&self, name: &str) -> bool {
        if self.exact_match {
            self.pattern
                .find(name)
                .map(|m| m.start() == 0 && m.end() == name.len())
                .unwrap_or(false)
        } else {
            self.pattern.is_match(name)
        }
    }
}

/// Decide the download order for a directory or file name.
///
/// Returns `0` when the entry must never download, `1` when it should, and
/// `>= 2` for entries that only download as a fallback when nothing better
/// exists. Lower non-zero values win when orders are combined.
pub fn name_should_download(filters: &[FilenameFilter], name: &str, is_directory: bool) -> u32 {
    let mut statuses = Vec::new();
    for filter in filters {
        if !filter.applies_to(is_directory) {
            continue;
        }
        let matched = filter.matches(name);
        let keep = match filter.kind {
            FilterKind::Include => matched,
            FilterKind::Exclude => !matched,
        };
        let mut order = u32::from(keep);
        if !keep && filter.disable_when_nothing_to_download {
            order = filter.disable_order + 1;
        }
        if order == 0 {
            return 0;
        }
        statuses.push(order);
    }
    statuses.into_iter().max().unwrap_or(1)
}

/// Combine a parent order with a child order, keeping the more restrictive one.
pub fn combine_order(parent: u32, child: u32) -> u32 {
    if parent == 0 || child == 0 {
        0
    } else if parent == 1 || child == 1 {
        parent.max(child)
    } else {
        parent.min(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exclude(pattern: &str, is_dir: bool) -> FilenameFilter {
        let range = if is_dir {
            FilterRange::Directory
        } else {
            FilterRange::File
        };
        FilenameFilter::new(pattern, FilterKind::Exclude, range, true, false, false, 1)
            .expect("valid regex")
    }

    #[test]
    fn exclude_rule_drops_matches() {
        let filters = vec![exclude("効果音なし", true)];
        assert_eq!(name_should_download(&filters, "効果音なしver", true), 0);
        assert_eq!(name_should_download(&filters, "効果音ありver", true), 1);
    }

    #[test]
    fn range_scopes_rules() {
        let filters = vec![exclude("bonus", false)];
        assert_eq!(name_should_download(&filters, "bonus", true), 1);
        assert_eq!(name_should_download(&filters, "bonus", false), 0);
    }

    #[test]
    fn include_requires_match() {
        let filter = FilenameFilter::new(
            "flac",
            FilterKind::Include,
            FilterRange::File,
            true,
            false,
            false,
            1,
        )
        .expect("valid");
        assert_eq!(
            name_should_download(std::slice::from_ref(&filter), "track.flac", false),
            1
        );
        assert_eq!(name_should_download(&[filter], "track.mp3", false), 0);
    }

    #[test]
    fn exact_match_is_anchored() {
        let filter = FilenameFilter::new(
            "wav",
            FilterKind::Include,
            FilterRange::File,
            true,
            true,
            false,
            1,
        )
        .expect("valid");
        assert_eq!(name_should_download(&[filter], "wav", false), 1);
    }

    #[test]
    fn combine_orders() {
        assert_eq!(combine_order(0, 2), 0);
        assert_eq!(combine_order(1, 2), 2);
        assert_eq!(combine_order(2, 3), 2);
    }

    #[test]
    fn disabled_rule_falls_back() {
        let filter = FilenameFilter::new(
            "効果音あり",
            FilterKind::Include,
            FilterRange::Directory,
            true,
            false,
            true,
            2,
        )
        .expect("valid");
        assert_eq!(name_should_download(&[filter], "other", true), 3);
    }
}
