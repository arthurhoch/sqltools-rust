use super::{Gap, Lexeme, inline_width};

#[derive(Default)]
pub(super) struct Predicates {
    groups: Vec<Group>,
}

struct Group {
    query: usize,
    open: usize,
    parentheses: usize,
    indent: usize,
    between: bool,
}

impl Predicates {
    pub(super) fn place(
        &mut self,
        tokens: &[Lexeme<'_>],
        index: usize,
        query_depth: (usize, usize),
        predicate_indent: Option<usize>,
        mut placement: (Gap, usize),
    ) -> (Gap, usize) {
        let (query, parentheses) = query_depth;
        let token = tokens[index];
        if token.text == ")"
            && let Some(group) = self
                .groups
                .pop_if(|group| group.query == query && group.parentheses == parentheses)
        {
            return (Gap::OneLine, group.indent);
        }

        if let Some(group) = self.groups.last_mut().filter(|group| group.query == query) {
            let mut line = index == group.open + 1;
            if group.parentheses == parentheses {
                if token.word("BETWEEN") {
                    group.between = true;
                } else if token.word("AND") && group.between {
                    group.between = false;
                } else if token.any_word(&["AND", "OR"]) {
                    line = true;
                }
            }
            placement = (
                if line {
                    Gap::OneLine
                } else if token.comment() {
                    Gap::KeepLine
                } else {
                    Gap::Inline
                },
                group.indent + 1,
            );
        }

        if token.text == "("
            && let Some(indent) = predicate_indent
            && expanded(&tokens[index + 1..])
        {
            let indent = self
                .groups
                .last()
                .filter(|group| group.query == query)
                .map_or(indent, |group| group.indent + 1);
            self.groups.push(Group {
                query,
                open: index,
                parentheses: parentheses + 1,
                indent,
                between: false,
            });
        }
        placement
    }
}

fn expanded(tokens: &[Lexeme<'_>]) -> bool {
    if tokens
        .iter()
        .find(|token| !token.comment())
        .is_none_or(|token| token.any_word(&["SELECT", "WITH"]))
    {
        return false;
    }
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().copied().enumerate() {
        match token.text {
            "(" => depth += 1,
            ")" if depth == 0 => return inline_width(&tokens[..index]) > 60,
            ")" => depth -= 1,
            _ => {}
        }
    }
    false
}
