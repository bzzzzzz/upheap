//! The commands, one module per category and one file per verb. Each file holds its args and its `run`, the flow
//! that makes the calls and writes the output.

pub mod auth;
pub mod comment;
pub mod doc;
pub mod guide;
pub mod heap;
pub(crate) mod heap_api;
pub mod item;
pub mod jira;
pub mod notification;
pub mod parameter;
pub mod question;
pub mod step;
pub mod tag;
pub mod team;
pub mod work;

use clap::Args;
use serde::de::DeserializeOwned;

/// The flag of the commands that work in a heap.
#[derive(Args, Clone, Debug)]
pub struct HeapArgs {
    /// The heap to work in: team/heap, or a heap slug only one of your teams has. Beats UPHEAP_HEAP and the
    /// default from `upheap heap use`
    #[arg(long = "heap", value_name = "HEAP")]
    pub name: Option<String>,
}

/// The flags every command takes.
#[derive(Args, Clone, Debug)]
pub struct SharedArgs {
    /// Print the server's response body as it came, and a refusal's problem body on stderr
    #[arg(long, conflicts_with = "quiet")]
    pub json: bool,
    /// Print only what a script needs next, such as item keys one per line
    #[arg(long, short)]
    pub quiet: bool,
    /// The server's address, such as https://upheap.example.com. Beats UPHEAP_SERVER and the config file, but
    /// with UPHEAP_TOKEN or UPHEAP_RUN set it must name the server they are for
    #[arg(long, value_name = "URL")]
    pub server: Option<String>,
}

/// A command line that clap accepts but that asks for two things that don't go together. Checked before any request.
#[derive(Debug, thiserror::Error)]
pub enum UsageError {
    #[error(
        "{server} didn't publish how the CLI signs in (the sign-on proxy may block it); give --issuer and --client-id"
    )]
    NoPublishedSettings { server: String },
    #[error(
        "--device signs in at the identity provider of a sign-on proxy, and {server} didn't say it has one; give --issuer and --client-id, or leave out --device"
    )]
    DeviceWithoutProvider { server: String },
    #[error(
        "--client-cert is only for a server behind a sign-on proxy, and {server} didn't say it has one; give --issuer and --client-id, or leave out --client-cert"
    )]
    ClientCertWithoutProvider { server: String },
    #[error("{flag} names `{name}`, which can't be a header name")]
    BadHeaderName { flag: &'static str, name: String },
    #[error("--sort-parameter sorts by a custom parameter, so it doesn't go with --sort {sort}; leave out one of them")]
    SortWithSortParameter { sort: String },
    #[error("--tag with --all-heaps needs --team: a tag belongs to a team or to one heap")]
    AllHeapsTagWithoutTeam,
    #[error("--sort parameter needs the parameter to sort by: add --sort-parameter <name>")]
    SortWithoutParameter,
    #[error("`{item}` is in {item_heap}, but --heap says {flag_heap}; leave out one of them")]
    ItemInOtherHeap {
        item: String,
        item_heap: String,
        flag_heap: String,
    },
    #[error("`{name}` can't be a tag: {reason}")]
    BadNewTag { name: String, reason: String },
    #[error("--tag and --untag both name {name}")]
    TagAndUntag { name: String },
    #[error("--parameter and --no-parameter both name {name}; give it once")]
    ParameterAndNoParameter { name: String },
    #[error("{flag} names {name} twice; give it once")]
    ParameterTwice { flag: &'static str, name: String },
    #[error("can't read stdin as text for {flag} -")]
    UnreadableStdin {
        flag: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("can't read {path} for {flag}")]
    UnreadableFile {
        flag: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "{flag} names {path}, which is outside the working directory; in a run (UPHEAP_RUN set), a file flag reads only - (stdin) or a file under {dir}"
    )]
    FileOutsideWorkingDir {
        flag: &'static str,
        path: String,
        dir: String,
    },
    #[error("`{step}` is a step of another item than `{item}`; name a step of {item}, or just its number")]
    StepInOtherItem { step: String, item: String },
    #[error("`{document}` is a document of another item than `{item}`; name a document of {item}, or just its number")]
    DocumentInOtherItem { document: String, item: String },
    #[error("{given} --step flags is too many: a task has at most {max} steps")]
    TooManySteps { given: usize, max: usize },
    #[error("--order must name every option of {parameter} once: missing {}", missing.join(", "))]
    OrderMissesOptions { parameter: String, missing: Vec<String> },
    #[error("--order names {option} twice")]
    OrderRepeatsOption { option: String },
    #[error("--replace-with names {option}, the option being archived; name another option of {parameter}")]
    ReplaceWithItself { option: String, parameter: String },
    #[error(
        "`{name}` is a parameter of the team {team}, so it is changed with --team {team}; its weight in a heap is set with `upheap heap weights`"
    )]
    TeamParameterInHeap { name: String, team: String },
    #[error("can't read the image `{path}` (at {resolved}) named in the document")]
    UnreadableImage {
        path: String,
        resolved: String,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "the image `{path}` is outside the working directory; in a run (UPHEAP_RUN set), a document's images are read only from under {dir}"
    )]
    ImageOutsideWorkingDir { path: String, dir: String },
    #[error(
        "the image `{path}` is written with an escape or an entity, which can't be replaced safely; write its path as it is"
    )]
    ImagePathNotLiteral { path: String },
    #[error("the server refused the image `{path}`: {reason}")]
    ImageRefused { path: String, reason: String },
    #[error("--file has no `# ` heading to take the title from; add one or give --title")]
    NoDocumentTitle,
    #[error("give the reply: --pick a choice, or --comment")]
    EmptyReply,
    #[error("UPHEAP_RUN isn't a run ID")]
    BadRunEnv,
    #[error(
        "--server {server} isn't the server UPHEAP_TOKEN is for: the token goes only to the server UPHEAP_SERVER or the config file names; set UPHEAP_SERVER instead"
    )]
    ServerNotTokens { server: String },
    #[error("--server {server} isn't this run's server: inside a run, commands talk only to UPHEAP_SERVER")]
    ServerNotRuns { server: String },
    #[error("work claim starts a run; unset UPHEAP_RUN first")]
    ClaimInRun,
    #[error("work {verb} is the loop's, for a run that ended; unset UPHEAP_RUN and UPHEAP_REVIEW first")]
    ReviewInRun { verb: &'static str },
    #[error("work run starts runs; unset UPHEAP_RUN first")]
    RunInRun,
    #[error("--workers {workers} runs several agents at once, and each needs a directory of its own: add --root <DIR>")]
    WorkersWithoutRoot { workers: u8 },
    #[error("work {verb} runs inside a run: set UPHEAP_RUN")]
    NeedsRun { verb: &'static str },
    #[error("{flag} {rule:?}: {reason}")]
    BadAllowRule {
        flag: &'static str,
        rule: String,
        reason: &'static str,
    },
}

/// Reads a flag's value the way the API spells it, such as `in_progress` or `nice_to_have`, into the API's type.
pub fn parse_api_value<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    T::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(raw))
        .map_err(|err| err.to_string())
}
