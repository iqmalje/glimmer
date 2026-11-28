//! Locate YAML list and comment byte ranges without deserializing hand-written rules.

use super::{Assignments, Rule};
use anyhow::{Context, Result, bail, ensure};
use std::ops::Range;
use tree_sitter::{Node, Parser};

pub(super) const BEGIN: &str = "# glaze-hud:begin";
pub(super) const END: &str = "# glaze-hud:end";

/// The only source range the editor may replace, plus its surrounding YAML layout.
pub(super) struct Block {
    range: Range<usize>,
    marked: bool,
    create_list: bool,
    indent: usize,
    key_indent: usize,
    style: Style,
}

/// Block sequences need dashes; flow sequences need separators between adjacent items.
enum Style {
    Block {
        has_other_items: bool,
    },
    Flow {
        leading_comma: bool,
        following_item: bool,
        following_comma: bool,
    },
}

impl Block {
    /// Index the surrounding syntax for offsets; only the managed body is decoded as rules.
    pub(super) fn locate(text: &str) -> Result<Self> {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_yaml::LANGUAGE.into())?;
        let tree = parser
            .parse(text, None)
            .context("could not locate YAML source ranges")?;
        let root = tree.root_node();
        let documents = children_of_kind(root, "document");
        ensure!(documents.len() <= 1, "expected one GlazeWM config document");
        let doc = documents.first().copied().unwrap_or(root);
        let flow_map = child(doc, "flow_node").and_then(|n| child(n, "flow_mapping"));
        let mapping = child(doc, "block_node")
            .and_then(|n| child(n, "block_mapping"))
            .or(flow_map);
        // A syntax error in another section can leave complete top-level pairs directly
        // under the recovery node. Their source ranges are still usable.
        let pair_kind = if flow_map.is_some() {
            "flow_pair"
        } else {
            "block_mapping_pair"
        };
        let pairs = children_of_kind(mapping.unwrap_or(root), pair_kind);
        let mut matches = pairs.iter().enumerate().filter(|(_, pair)| {
            pair.child_by_field_name("key").is_some_and(|key| {
                let source = &text[key.byte_range()];
                source == "window_rules"
                    || (source.starts_with(['\'', '"'])
                        && serde_yaml_ng::from_str::<String>(source)
                            .is_ok_and(|s| s == "window_rules"))
            })
        });
        let Some((index, pair)) = matches.next() else {
            ensure!(
                !root.has_error(),
                "could not locate window_rules in an invalid YAML document"
            );
            return Self::missing_list(text, doc, mapping, pairs.first().copied());
        };
        ensure!(
            matches.next().is_none(),
            "multiple top-level window_rules keys"
        );
        let key_indent = indentation(text, pair.start_byte());
        let colon = child(*pair, ":").context("missing window_rules colon")?;
        let section_end = pairs
            .get(index + 1)
            .copied()
            .or_else(|| {
                if root.is_error() {
                    pair.next_named_sibling()
                } else {
                    None
                }
            })
            .or_else(|| child(doc, "..."))
            .map_or(text.len(), |n| line_start(text, n.start_byte()));
        let section_end = if flow_map.is_some() {
            pair.end_byte()
        } else {
            section_end
        };
        let markers = marker_range(root, text, colon.end_byte()..section_end)?;
        let value = pair.child_by_field_name("value");
        let sequence =
            value.and_then(|v| child(v, "block_sequence").or_else(|| child(v, "flow_sequence")));
        ensure!(
            value.is_none() || sequence.is_some(),
            "window_rules must be a list"
        );
        ensure!(!pair.has_error(), "invalid window_rules YAML");
        ensure!(
            flow_map.is_none() || sequence.is_some(),
            "expected square brackets around window_rules in a flow mapping"
        );
        if let Some(seq) = sequence.filter(|n| n.kind() == "flow_sequence") {
            // A flow sequence wholly between the markers is itself the managed body.
            if !markers
                .as_ref()
                .is_some_and(|r| r.start <= seq.start_byte() && seq.end_byte() <= r.end)
            {
                return Self::flow(seq, markers, key_indent);
            }
        }
        Self::block_sequence(text, sequence, markers, key_indent, colon.end_byte())
    }

    /// Choose where to create the missing list without changing an adjacent YAML value.
    fn missing_list(
        text: &str,
        doc: Node<'_>,
        mapping: Option<Node<'_>>,
        first_pair: Option<Node<'_>>,
    ) -> Result<Self> {
        ensure!(
            mapping.is_some()
                || (child(doc, "block_node").is_none() && child(doc, "flow_node").is_none()),
            "expected a top-level config mapping"
        );
        if let Some(map) = mapping.filter(|node| node.kind() == "flow_mapping") {
            let at = child(map, "{").context("missing opening brace")?.end_byte();
            return Ok(Self {
                range: at..at,
                marked: false,
                create_list: true,
                indent: 2,
                key_indent: 0,
                style: Style::Flow {
                    leading_comma: false,
                    following_item: false,
                    following_comma: false,
                },
            });
        }
        // Appending a newline can change the value of a final block scalar.
        let before = if !text.ends_with('\n') {
            first_pair
        } else {
            None
        };
        let at = before
            .or_else(|| child(doc, "..."))
            .map_or(text.len(), |n| {
                let start = line_start(text, n.start_byte());
                if start == 0 && text.starts_with('\u{feff}') {
                    '\u{feff}'.len_utf8()
                } else {
                    start
                }
            });
        let key_indent = mapping.map_or(0, |n| indentation(text, n.start_byte()));
        Ok(Self {
            range: at..at,
            marked: false,
            create_list: true,
            indent: key_indent + 2,
            key_indent,
            style: Style::Block {
                has_other_items: false,
            },
        })
    }

    /// Locate whole items in a block sequence and infer indentation from its siblings.
    fn block_sequence(
        text: &str,
        sequence: Option<Node<'_>>,
        markers: Option<Range<usize>>,
        key_indent: usize,
        header_end: usize,
    ) -> Result<Self> {
        let items = sequence
            .map(|n| children_of_kind(n, "block_sequence_item"))
            .unwrap_or_default();
        let last = items.last().map(|n| last_token(*n));
        let at = after_line(text, last.map_or(header_end, |n| n.end_byte()));
        if let Some(scalar) = last.filter(|n| markers.is_none() && n.kind() == "block_scalar") {
            let header = text[scalar.byte_range()].lines().next().unwrap_or_default();
            // Clip chomping gains a line break at EOF; keep chomping loses its trailing blank lines.
            ensure!(
                !header.contains('+') && (header.contains('-') || text[..at].ends_with('\n')),
                "the last window rule ends in a multi-line string that the managed block would \
                 change; add the {BEGIN} and {END} comments by hand"
            );
        }
        let range = markers.clone().unwrap_or(at..at);
        for item in &items {
            let span = item.start_byte()..last_token(*item).end_byte();
            ensure!(
                span.end <= range.start
                    || span.start >= range.end
                    || (range.start <= span.start && span.end <= range.end),
                "a managed block marker splits a hand-written rule"
            );
        }
        let has_other_items = items.iter().any(|n| !range.contains(&n.start_byte()));
        let indent = items.first().map_or_else(
            || {
                markers
                    .as_ref()
                    .map_or(key_indent + 2, |r| indentation(text, r.end))
            },
            |n| indentation(text, n.start_byte()),
        );
        Ok(Self {
            range,
            marked: markers.is_some(),
            create_list: false,
            indent,
            key_indent,
            style: Style::Block { has_other_items },
        })
    }

    /// Locate a block inside square brackets and account for commas owned by the user.
    fn flow(sequence: Node<'_>, markers: Option<Range<usize>>, key_indent: usize) -> Result<Self> {
        let close = child(sequence, "]")
            .context("unterminated window_rules flow list")?
            .start_byte();
        let range = markers.clone().unwrap_or(close..close);
        ensure!(
            sequence.start_byte() < range.start && range.end <= close,
            "managed block must be inside window_rules brackets"
        );
        let mut cursor = sequence.walk();
        let tokens: Vec<_> = sequence
            .children(&mut cursor)
            .filter(|n| !n.is_extra())
            .collect();
        ensure!(
            !tokens.iter().any(
                |n| n.start_byte() < range.start && range.start < n.end_byte()
                    || n.start_byte() < range.end && range.end < n.end_byte()
            ),
            "marker splits a flow rule"
        );
        let before = tokens.iter().rev().find(|n| n.end_byte() <= range.start);
        let after = tokens.iter().find(|n| n.start_byte() >= range.end);
        let leading_comma = before.is_some_and(|n| !matches!(n.kind(), "[" | ","));
        let following_item = after.is_some_and(|n| n.kind() != "]");
        let following_comma = after.is_some_and(|n| n.kind() == ",");
        Ok(Self {
            range,
            marked: markers.is_some(),
            create_list: false,
            indent: key_indent + 2,
            key_indent,
            style: Style::Flow {
                leading_comma,
                following_item,
                following_comma,
            },
        })
    }

    /// Decode only the enclosed YAML sequence and reject lossy conversions to assignments.
    pub(super) fn read(&self, text: &str) -> Result<Assignments> {
        let mut assignments = Assignments::new();
        let body = &text[self.range.clone()];
        if !self.marked
            || body
                .lines()
                .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#'))
        {
            return Ok(assignments);
        }
        let wrapped;
        let yaml = match self.style {
            Style::Block { .. } => body,
            Style::Flow { leading_comma, .. } => {
                let body = body.trim();
                let entries = if leading_comma {
                    body.strip_prefix(',').context("missing flow separator")?
                } else {
                    body
                };
                wrapped = format!("[{entries}\n]");
                &wrapped
            }
        };
        let rules: Vec<Rule> =
            serde_yaml_ng::from_str(yaml).context("invalid glaze-hud managed rules")?;
        for rule in rules {
            let (app, workspace) = rule.into_assignment()?;
            ensure!(
                !assignments.contains_key(&app),
                "multiple assignments for {app}"
            );
            assignments.insert(app, workspace);
        }
        Ok(assignments)
    }

    /// Splice the rendered lines into the original byte string.
    pub(super) fn replace(&self, text: &str, assignments: &Assignments) -> Result<String> {
        let nl = if text
            .split_once('\n')
            .is_some_and(|(first, _)| first.ends_with('\r'))
        {
            "\r\n"
        } else {
            "\n"
        };
        let indent = " ".repeat(self.indent);
        let mut output = text[..self.range.start].to_owned();
        if !self.marked {
            if !output.is_empty() && output != "\u{feff}" && !output.ends_with('\n') {
                output.push_str(nl);
            }
            if self.create_list {
                let brackets = if matches!(self.style, Style::Flow { .. }) {
                    " ["
                } else {
                    ""
                };
                output.push_str(&format!(
                    "{}window_rules:{brackets}{nl}",
                    " ".repeat(self.key_indent)
                ));
            }
            output.push_str(&format!("{indent}{BEGIN}{nl}"));
        }
        match self.style {
            Style::Block { has_other_items } => {
                if assignments.is_empty() && !has_other_items {
                    output.push_str(&format!("{}[]{nl}", " ".repeat(self.key_indent + 2)));
                }
                for (app, workspace) in assignments {
                    let rule = Rule::new(app, workspace)?;
                    let command = serde_json::to_string(&rule.commands[0])?;
                    let process = serde_json::to_string(app)?;
                    output.push_str(&format!("{indent}- commands: [{command}]{nl}{indent}  match:{nl}{indent}    - window_process: {{ equals: {process} }}{nl}{indent}  on: [manage]{nl}"));
                }
            }
            Style::Flow {
                leading_comma,
                following_item,
                following_comma,
            } => {
                ensure!(
                    !assignments.is_empty() || !following_comma || leading_comma,
                    "clearing this block would leave a hand-written comma without an item"
                );
                if leading_comma
                    && (!assignments.is_empty() || (following_item && !following_comma))
                {
                    output.push_str(&format!("{indent},{nl}"));
                }
                for (i, (app, workspace)) in assignments.iter().enumerate() {
                    let rule = Rule::new(app, workspace)?;
                    let comma = if i + 1 < assignments.len() || (following_item && !following_comma)
                    {
                        ","
                    } else {
                        ""
                    };
                    output.push_str(&format!(
                        "{indent}{}{comma}{nl}",
                        serde_json::to_string(&rule)?
                    ));
                }
            }
        }
        if !self.marked {
            output.push_str(&format!("{indent}{END}{nl}"));
            if matches!(self.style, Style::Flow { .. }) {
                output.push_str(&indent);
                if self.create_list {
                    output.push_str("],");
                }
            }
        }
        output.push_str(&text[self.range.end..]);
        Ok(output)
    }
}

/// Collect immediate children of one syntax kind.
fn children_of_kind<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|n| n.kind() == kind)
        .collect()
}

/// Find an immediate syntax child, including punctuation.
fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|n| n.kind() == kind)
}

/// Find the last token, excluding trailing comment nodes.
fn last_token(mut node: Node<'_>) -> Node<'_> {
    loop {
        if node.kind() == "block_scalar" {
            return node;
        }
        let mut cursor = node.walk();
        let Some(last) = node.children(&mut cursor).filter(|n| !n.is_extra()).last() else {
            return node;
        };
        node = last;
    }
}

/// Get the beginning of the line containing an offset.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Count the YAML indentation on a source line, excluding any leading UTF-8 BOM.
fn indentation(text: &str, at: usize) -> usize {
    text[line_start(text, at)..]
        .trim_start_matches('\u{feff}')
        .bytes()
        .take_while(|&b| b == b' ')
        .count()
}

/// Advance to the next line boundary, preserving existing CRLF and inline comments.
fn after_line(text: &str, at: usize) -> usize {
    if text[..at].ends_with('\n') {
        return at;
    }
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// Find both standalone comment lines in the section, ignoring literal scalar contents.
fn marker_range(root: Node<'_>, text: &str, section: Range<usize>) -> Result<Option<Range<usize>>> {
    let mut markers = Vec::new();
    let mut at = section.start;
    for line in text
        .get(section)
        .context("invalid window_rules boundaries")?
        .split_inclusive('\n')
    {
        let trimmed = line.trim();
        if matches!(trimmed, BEGIN | END) && text[line_start(text, at)..at].trim().is_empty() {
            let token = at + line.len() - line.trim_start().len();
            let node = root.descendant_for_byte_range(token, token + trimmed.len());
            if node.is_some_and(|n| n.kind() == "comment") {
                markers.push((trimmed, at..at + line.len()));
            }
        }
        at += line.len();
    }
    match markers.as_slice() {
        [] => Ok(None),
        [(BEGIN, begin), (END, end)] => Ok(Some(begin.end..end.start)),
        _ => bail!("expected one ordered pair of glaze-hud marker comments inside window_rules"),
    }
}
