use aho_corasick::AhoCorasick;
use std::borrow::Cow;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PatternMatch {
    pub pattern_index: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogMatch {
    pub line: usize,
    pub pattern_index: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum Algorithm {
    Naive,
    AhoCorasick,
}

impl Algorithm {
    pub fn name(self) -> &'static str {
        match self {
            Self::Naive => "naive",
            Self::AhoCorasick => "aho",
        }
    }
}

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("模式 {index} 是空字符串")]
    EmptyPattern { index: usize },

    #[error("模式 {index} 包含换行，无法执行逐行扫描")]
    MultilinePattern { index: usize },

    #[error(transparent)]
    Build(#[from] aho_corasick::BuildError),
}

fn validate_patterns(patterns: &[String]) -> Result<(), ScanError> {
    for (index, pattern) in patterns.iter().enumerate() {
        if pattern.is_empty() {
            return Err(ScanError::EmptyPattern { index });
        }

        if pattern.contains('\n') || pattern.contains('\r') {
            return Err(ScanError::MultilinePattern { index });
        }
    }

    Ok(())
}

pub struct MultiScanner {
    patterns: Vec<String>,
    automaton: AhoCorasick,
}

impl MultiScanner {
    pub fn new(patterns: Vec<String>) -> Result<Self, ScanError> {
        validate_patterns(&patterns)?;

        let automaton = AhoCorasick::new(patterns.iter().map(String::as_str))?;

        Ok(Self {
            patterns,
            automaton,
        })
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }
}

impl MultiScanner {
    pub fn naive_scan(&self, text: &str) -> Vec<PatternMatch> {
        let text_bytes = text.as_bytes();
        let mut matches = Vec::new();

        for start in 0..=text_bytes.len() {
            for (pattern_index, pattern) in self.patterns.iter().enumerate() {
                let pattern_bytes = pattern.as_bytes();

                if text_bytes[start..].starts_with(pattern_bytes) {
                    matches.push(PatternMatch {
                        pattern_index,
                        start,
                        end: start + pattern_bytes.len(),
                    });
                }
            }
        }

        sort_matches(&mut matches);
        matches
    }
}

fn sort_matches(matches: &mut [PatternMatch]) {
    matches.sort_by_key(|item| (item.start, item.end, item.pattern_index));
}

impl MultiScanner {
    pub fn aho_scan(&self, text: &str) -> Vec<PatternMatch> {
        let mut matches: Vec<PatternMatch> = self
            .automaton
            .find_overlapping_iter(text)
            .map(|item| PatternMatch {
                pattern_index: item.pattern().as_usize(),
                start: item.start(),
                end: item.end(),
            })
            .collect();

        sort_matches(&mut matches);
        matches
    }

    pub fn scan(&self, text: &str, algorithm: Algorithm) -> Vec<PatternMatch> {
        match algorithm {
            Algorithm::Naive => self.naive_scan(text),
            Algorithm::AhoCorasick => self.aho_scan(text),
        }
    }
}

pub fn normalize_text(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

impl MultiScanner {
    pub fn scan_log(&self, text: &str, algorithm: Algorithm) -> Vec<LogMatch> {
        let normalized = normalize_text(text);
        let mut output = Vec::new();

        for (line_index, line) in normalized.split('\n').enumerate() {
            let matches = self.scan(line, algorithm);

            for item in matches {
                output.push(LogMatch {
                    line: line_index + 1,
                    pattern_index: item.pattern_index,
                    start: item.start,
                    end: item.end,
                });
            }
        }

        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanner(patterns: &[&str]) -> MultiScanner {
        MultiScanner::new(patterns.iter().map(|value| value.to_string()).collect()).unwrap()
    }

    #[test]
    fn empty_and_multiline_patterns_are_rejected() {
        assert!(matches!(
            MultiScanner::new(vec!["error".to_owned(), "".to_owned()]),
            Err(ScanError::EmptyPattern { index: 1 })
        ));

        assert!(matches!(
            MultiScanner::new(vec!["two\nlines".to_owned()]),
            Err(ScanError::MultilinePattern { index: 0 })
        ));
    }

    #[test]
    fn duplicate_and_overlapping_patterns_match_expected_positions() {
        let scanner = scanner(&["aba", "ba", "bab", "aba"]);
        let expected = vec![
            PatternMatch {
                pattern_index: 0,
                start: 0,
                end: 3,
            },
            PatternMatch {
                pattern_index: 3,
                start: 0,
                end: 3,
            },
            PatternMatch {
                pattern_index: 1,
                start: 1,
                end: 3,
            },
            PatternMatch {
                pattern_index: 2,
                start: 1,
                end: 4,
            },
            PatternMatch {
                pattern_index: 0,
                start: 2,
                end: 5,
            },
            PatternMatch {
                pattern_index: 3,
                start: 2,
                end: 5,
            },
            PatternMatch {
                pattern_index: 1,
                start: 3,
                end: 5,
            },
        ];

        assert_eq!(scanner.naive_scan("ababa"), expected);
        assert_eq!(scanner.aho_scan("ababa"), expected);
    }

    #[test]
    fn unicode_matches_use_valid_utf8_byte_boundaries() {
        let scanner = scanner(&["Rust", "诈骗"]);
        let text = "Rust 防诈骗 Rust";
        let matches = scanner.aho_scan(text);

        assert_eq!(matches.len(), 3);
        for item in matches {
            let matched = &text[item.start..item.end];
            assert!(matched == "Rust" || matched == "诈骗");
        }
    }

    #[test]
    fn cow_borrows_without_crlf_and_scan_reports_lines() {
        assert!(matches!(normalize_text("plain"), Cow::Borrowed(_)));
        assert!(matches!(normalize_text("a\r\nb"), Cow::Owned(_)));

        let scanner = scanner(&["Rust", "诈骗"]);
        let matches = scanner.scan_log("Rust\r\n诈骗 Rust\r\n", Algorithm::AhoCorasick);

        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0].line, 1);
        assert_eq!((matches[0].start, matches[0].end), (0, 4));
        assert_eq!(matches[1].line, 2);
        assert_eq!((matches[1].start, matches[1].end), (0, 6));
        assert_eq!(matches[2].line, 2);
        assert_eq!((matches[2].start, matches[2].end), (7, 11));
    }

    #[test]
    fn long_text_naive_and_aho_return_same_results() {
        let scanner = scanner(&["error", "timeout", "or", "error"]);
        let text = "error timeout warning error".repeat(500);

        let naive = scanner.naive_scan(&text);
        let aho = scanner.aho_scan(&text);

        assert_eq!(naive, aho);
        assert!(!naive.is_empty());
    }
}

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

#[pyclass(name = "Scanner")]
struct PyScanner {
    scanner: MultiScanner,
}

fn config_error(error: ScanError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

fn parse_python_algorithm(value: &str) -> PyResult<Algorithm> {
    match value {
        "naive" => Ok(Algorithm::Naive),
        "aho" => Ok(Algorithm::AhoCorasick),
        _ => Err(PyValueError::new_err("algorithm 必须是 'naive' 或 'aho'")),
    }
}

#[pymethods]
impl PyScanner {
    #[new]
    fn new(patterns: Vec<String>) -> PyResult<Self> {
        let scanner = MultiScanner::new(patterns).map_err(config_error)?;
        Ok(Self { scanner })
    }

    #[getter]
    fn pattern_count(&self) -> usize {
        self.scanner.patterns().len()
    }

    fn scan(
        &self,
        py: Python<'_>,
        text: &str,
        algorithm: &str,
    ) -> PyResult<Vec<(usize, usize, usize)>> {
        let algorithm = parse_python_algorithm(algorithm)?;

        let matches = py.detach(|| self.scanner.scan(text, algorithm));

        Ok(matches
            .into_iter()
            .map(|item| (item.pattern_index, item.start, item.end))
            .collect())
    }

    fn scan_batch(
        &self,
        py: Python<'_>,
        texts: Vec<String>,
        algorithm: &str,
    ) -> PyResult<Vec<Vec<(usize, usize, usize)>>> {
        let algorithm = parse_python_algorithm(algorithm)?;

        let batches = py.detach(|| {
            texts
                .iter()
                .map(|text| self.scanner.scan(text, algorithm))
                .collect::<Vec<_>>()
        });

        Ok(batches
            .into_iter()
            .map(|matches| {
                matches
                    .into_iter()
                    .map(|item| (item.pattern_index, item.start, item.end))
                    .collect()
            })
            .collect())
    }
}

#[pyfunction]
fn scan_once(
    py: Python<'_>,
    text: &str,
    patterns: Vec<String>,
    algorithm: &str,
) -> PyResult<Vec<(usize, usize, usize)>> {
    let algorithm = parse_python_algorithm(algorithm)?;
    let scanner = MultiScanner::new(patterns).map_err(config_error)?;
    let matches = py.detach(|| scanner.scan(text, algorithm));

    Ok(matches
        .into_iter()
        .map(|item| (item.pattern_index, item.start, item.end))
        .collect())
}

#[pymodule]
fn week14_python_scanner(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyScanner>()?;
    module.add_function(wrap_pyfunction!(scan_once, module)?)?;
    Ok(())
}
