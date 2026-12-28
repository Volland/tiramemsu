//! MCP prompts that teach the memory verbs (OpenSpec change
//! `add-mcp-prompts-resources`, design P4).
//!
//! A prompt is built at call time from the tools the server lists, so a step
//! never names a tool the configuration hides: it falls back (for
//! `merge_back`, to `request_merge_back`) or is left out.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value as J};

use crate::resources::RpcError;

/// One argument of a prompt.
struct Arg {
    name: &'static str,
    description: &'static str,
    required: bool,
}

/// A prompt definition.
struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    args: &'static [Arg],
    /// Offered in read-only mode.
    reads_only: bool,
}

const BRANCH: Arg = Arg {
    name: "branch",
    description: "Work on this fork (its label or UUID) instead of the main memory.",
    required: false,
};

const PROMPTS: &[Prompt] = &[
    Prompt {
        name: "record-what-you-learned",
        title: "Record what you learned",
        description: "Write what you learned as statements with a source, confirm repeats, \
                      supersede corrections, derive conclusions and checkpoint the result.",
        args: &[
            Arg {
                name: "topic",
                description: "What the facts are about.",
                required: false,
            },
            Arg {
                name: "source",
                description: "Where the facts come from (a document, a person, a tool).",
                required: false,
            },
            BRANCH,
        ],
        reads_only: false,
    },
    Prompt {
        name: "check-before-you-answer",
        title: "Check memory before you answer",
        description: "Recall what memory holds about a question, look at conflicting values, \
                      cite statement ids and reuse saved answers only when they are fresh.",
        args: &[
            Arg {
                name: "question",
                description: "The question to answer.",
                required: true,
            },
            BRANCH,
        ],
        reads_only: true,
    },
    Prompt {
        name: "work-on-a-branch",
        title: "Work on a branch",
        description: "Fork the memory, do all work on the fork, then preview and merge it back \
                      or request a merge-back.",
        args: &[Arg {
            name: "label",
            description: "The fork's label, such as a git branch name.",
            required: true,
        }],
        reads_only: false,
    },
    Prompt {
        name: "review-a-merge",
        title: "Review a merge-back",
        description: "Preview merging a fork back, read its review reasons and digest, and look \
                      at pending requests and conflicts on the fork.",
        args: &[Arg {
            name: "branch",
            description: "The fork to review (its label or UUID).",
            required: true,
        }],
        reads_only: true,
    },
];

/// The tools that manage forks: they name the fork by their own argument and
/// take no `branch` of their own.
const FORK_TOOLS: &[&str] = &[
    "forks",
    "fork",
    "preview_merge_back",
    "request_merge_back",
    "merge_back",
    "merge_requests",
];

/// Whether `name` is offered under a configuration.
fn offered(p: &Prompt, read_only: bool) -> bool {
    !read_only || p.reads_only
}

/// `prompts/list`: the prompts this configuration offers.
// @tg: implements:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy]]
pub(crate) fn list(read_only: bool, titles: bool) -> J {
    let prompts: Vec<J> = PROMPTS
        .iter()
        .filter(|p| offered(p, read_only))
        .map(|p| {
            let mut out = json!({
                "name": p.name,
                "description": p.description,
                "arguments": p.args.iter().map(|a| json!({
                    "name": a.name, "description": a.description, "required": a.required,
                })).collect::<Vec<_>>(),
            });
            if titles {
                out["title"] = json!(p.title);
            }
            out
        })
        .collect();
    json!({ "prompts": prompts })
}

/// The steps of a prompt as text: numbered, each naming a listed tool and its
/// arguments, with `branch` in every memory-tool step when one is given.
struct Steps<'a> {
    listed: &'a BTreeSet<String>,
    branch: Option<&'a str>,
    lines: Vec<String>,
}

impl Steps<'_> {
    /// Adds a step for `tool` with example `args` and what it is for, if
    /// `tool` is listed.
    fn step(&mut self, tool: &str, args: J, why: &str) -> bool {
        if !self.listed.contains(tool) {
            return false;
        }
        let mut args = match args {
            J::Object(m) => m,
            _ => Map::new(),
        };
        if let Some(b) = self.branch {
            if !FORK_TOOLS.contains(&tool) {
                args.insert("branch".into(), json!(b));
            }
        }
        let n = self.lines.len() + 1;
        self.lines.push(format!(
            "{n}. Call `{tool}` with {}: {why}",
            J::Object(args)
        ));
        true
    }

    /// The first of `tools` that is listed, as a step.
    fn first(&mut self, tools: &[(&str, J, &str)]) {
        for (tool, args, why) in tools {
            if self.step(tool, args.clone(), why) {
                return;
            }
        }
    }

    fn text(self) -> String {
        self.lines.join("\n")
    }
}

fn arg<'a>(args: &'a J, name: &str) -> Result<Option<&'a str>, RpcError> {
    match args.get(name) {
        None | Some(J::Null) => Ok(None),
        Some(J::String(s)) if s.is_empty() => Ok(None),
        Some(J::String(s)) => Ok(Some(s)),
        Some(_) => Err(RpcError::new(
            crate::INVALID_PARAMS,
            format!("prompt argument {name:?} must be a string"),
        )),
    }
}

/// The steps that make sure the fork `label` exists before work on it.
fn ensure_fork(s: &mut Steps<'_>, label: &str) {
    s.step(
        "forks",
        json!({}),
        &format!("check whether a live fork labelled {label:?} exists."),
    );
    s.step(
        "fork",
        json!({ "label": label }),
        &format!("only if no live fork is labelled {label:?}, make it."),
    );
}

/// `prompts/get`.
///
/// # Errors
///
/// Invalid params for an unknown prompt, one this configuration does not
/// offer, a missing required argument or an argument that is not a string.
// @tg: implements:: [[openspec:mcp-memory-adapter#Memory prompts]]
pub(crate) fn get(
    name: &str,
    args: &J,
    listed: &BTreeSet<String>,
    read_only: bool,
) -> Result<J, RpcError> {
    let unknown = || RpcError::new(crate::INVALID_PARAMS, format!("unknown prompt {name:?}"));
    let p = PROMPTS
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(unknown)?;
    if !offered(p, read_only) {
        return Err(unknown());
    }
    if !(args.is_null() || args.is_object()) {
        return Err(RpcError::new(
            crate::INVALID_PARAMS,
            "prompt arguments are an object",
        ));
    }
    for a in p.args.iter().filter(|a| a.required) {
        if arg(args, a.name)?.is_none() {
            return Err(RpcError::new(
                crate::INVALID_PARAMS,
                format!("prompt {name:?} needs the argument {:?}", a.name),
            ));
        }
    }
    let branch = arg(args, "branch")?;
    let (intro, steps) = match name {
        "record-what-you-learned" => record(args, listed, branch)?,
        "check-before-you-answer" => check(args, listed, branch)?,
        "work-on-a-branch" => work(args, listed)?,
        _ => review(listed, branch.unwrap_or_default()),
    };
    let on = match (name, branch) {
        ("record-what-you-learned" | "check-before-you-answer", Some(b)) => format!(
            "\n\nWork on the fork {b:?}, not the main memory: every memory call below passes \
             \"branch\": {b:?}."
        ),
        _ => String::new(),
    };
    let text = format!("{intro}{on}\n\nSteps:\n{steps}");
    Ok(json!({
        "description": p.description,
        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }],
    }))
}

fn record(
    args: &J,
    listed: &BTreeSet<String>,
    branch: Option<&str>,
) -> Result<(String, String), RpcError> {
    let topic = arg(args, "topic")?;
    let source = arg(args, "source")?;
    let mut intro = String::from(
        "Record what you learned in this session in the Tiramemsu memory. Every fact is a \
         statement (s, p, o) with its own id (eid); nothing is deleted, so a correction \
         supersedes the old statement and both stay visible in history.",
    );
    if let Some(t) = topic {
        intro.push_str(&format!("\n\nTopic: {t}"));
    }
    if let Some(s) = source {
        intro.push_str(&format!("\nSource: {s}"));
    }
    let src = source.unwrap_or("<where it came from>");
    let mut s = Steps {
        listed,
        branch: None,
        lines: Vec::new(),
    };
    if let Some(b) = branch {
        ensure_fork(&mut s, b);
    }
    s.branch = branch;
    s.step(
        "assert",
        json!({ "s": {"iri": "urn:tiramemsu:v:<subject>"}, "p": {"iri": "urn:tiramemsu:v:<predicate>"},
                "o": "<value>", "onExisting": "confirm" }),
        "write each fact; \"onExisting\": \"confirm\" turns a repeat into a confirmation of the existing statement.",
    );
    s.step(
        "assert",
        json!({ "s": {"stmt": "<eid>"}, "p": {"iri": "urn:tiramemsu:v:source"}, "o": src }),
        "add a source layer to each new statement, using the eid the previous call returned.",
    );
    s.step(
        "supersede",
        json!({ "eid": "<old eid>", "patch": { "o": "<corrected value>" } }),
        "correct a fact that memory has wrong; the old statement stays in history.",
    );
    s.step(
        "derive",
        json!({ "s": {"iri": "urn:tiramemsu:v:<subject>"}, "p": {"iri": "urn:tiramemsu:v:<predicate>"},
                "o": "<conclusion>", "support": ["<eid>", "<eid>"] }),
        "record a conclusion together with the statements that support it.",
    );
    s.step(
        "checkpoint",
        json!({ "name": "<short name for this session>" }),
        "mark the end of the session so it can be diffed later.",
    );
    Ok((intro, s.text()))
}

fn check(
    args: &J,
    listed: &BTreeSet<String>,
    branch: Option<&str>,
) -> Result<(String, String), RpcError> {
    let question = arg(args, "question")?.unwrap_or_default();
    let intro = format!(
        "Before you answer, check what the Tiramemsu memory holds.\n\nQuestion: {question}\n\n\
         Answer only from statements you found, cite the statement id (eid) of each fact you \
         use, and say so when memory holds conflicting values or nothing at all."
    );
    let mut s = Steps {
        listed,
        branch,
        lines: Vec::new(),
    };
    s.step(
        "saved_answers",
        json!({}),
        "see whether an answer to this question is already saved; reuse one only if its status is \"fresh\" and it is not \"pending\".",
    );
    s.step(
        "check_answers",
        json!({}),
        "if a saved answer is \"pending\", check it first: it may turn \"recheck\" or \"stale\".",
    );
    s.first(&[
        (
            "recall",
            json!({ "text": question, "expand": 5 }),
            "recall the facts about the question by words and meaning, with their layers.",
        ),
        (
            "text_search",
            json!({ "text": question, "mode": "any" }),
            "find the facts about the question by words.",
        ),
    ]);
    s.step(
        "conflicts",
        json!({ "s": {"iri": "urn:tiramemsu:v:<subject>"} }),
        "for each subject you rely on, look at disagreeing values and the evidence for each.",
    );
    s.step(
        "query",
        json!({ "language": "sparql", "text": "<SELECT ...>", "provenance": true }),
        "read exactly what you need, with provenance, so every row carries its eid.",
    );
    s.step(
        "save_answer",
        json!({ "name": "<short name>", "language": "sparql", "text": "<the query you used>" }),
        "if the question will come back, save the answer so later sessions can tell when it goes out of date.",
    );
    Ok((intro, s.text()))
}

fn work(args: &J, listed: &BTreeSet<String>) -> Result<(String, String), RpcError> {
    let label = arg(args, "label")?.unwrap_or_default();
    let intro = format!(
        "Do this work on a fork of the Tiramemsu memory labelled {label:?}, so the main \
         memory changes only when the work is merged back. Pass \"branch\": {label:?} to every \
         memory tool; never name a file."
    );
    let mut s = Steps {
        listed,
        branch: None,
        lines: Vec::new(),
    };
    ensure_fork(&mut s, label);
    let n = s.lines.len() + 1;
    s.lines.push(format!(
        "{n}. Do the work with the memory tools (`assert`, `query`, ...), each with \"branch\": {label:?}."
    ));
    s.step(
        "preview_merge_back",
        json!({ "branch": label }),
        "when done, preview what merging back would do: insertions, retractions, conflicts and review reasons.",
    );
    if !s.step(
        "merge_back",
        json!({ "branch": label }),
        "if the preview is clean and has no review reasons, apply it; otherwise the server records a request.",
    ) {
        s.step(
            "request_merge_back",
            json!({ "branch": label, "note": "<what changed and why>" }),
            "ask a reviewer to merge the fork back; this server does not merge on its own.",
        );
    }
    Ok((intro, s.text()))
}

fn review(listed: &BTreeSet<String>, branch: &str) -> (String, String) {
    let intro = format!(
        "Review the merge-back of the fork {branch:?} into the main Tiramemsu memory. Report \
         what it inserts and retracts, every conflict and review reason, and the digest, and \
         say whether it is safe to merge."
    );
    let mut s = Steps {
        listed,
        branch: None,
        lines: Vec::new(),
    };
    s.step(
        "preview_merge_back",
        json!({ "branch": branch }),
        "dry-run the merge-back; read its review reasons, cascades and digest.",
    );
    s.step(
        "merge_requests",
        json!({}),
        "see whether a merge-back of this fork has been requested, and its note.",
    );
    s.branch = Some(branch);
    s.step(
        "conflicts",
        json!({ "s": {"iri": "urn:tiramemsu:v:<subject>"} }),
        "on the fork, look at disagreeing values for each subject the preview reports.",
    );
    (intro, s.text())
}
