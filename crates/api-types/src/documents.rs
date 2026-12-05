//! The endpoints that publish and read an item's documents: the request, and a document as they answer with it. A
//! document and its versions are never changed or deleted.

use domain::ValidationError;
use domain::comment::CommentBody;
use domain::document::{BlockKind, NewDocumentVersion};
use domain::document_diff::{BlockChange, BlockSide, DiffBlock};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditTextDiffDto;
use crate::common::UserRefDto;

/// A title and Markdown source to publish, as a document's first version or as its next one.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = PublishDocumentRequest)]
pub struct PublishDocumentDto {
    /// The version's title: trimmed, 1 to 300 characters.
    pub title: String,
    /// The Markdown, kept exactly as sent, line endings included. It can't be blank, and is at most 1 MB. An image is `![alt](image:<sha256>)`, an address from uploading it to the item; each version may name only so many distinct ones as the server allows. Raw HTML is
    /// allowed and becomes a block of kind `html`, which clients render as text.
    pub source: String,
}

impl PublishDocumentDto {
    /// The version to publish. Fails when the title or the source isn't valid.
    pub fn to_new_version(&self) -> Result<NewDocumentVersion, ValidationError> {
        NewDocumentVersion::parse(&self.title, &self.source)
    }
}

/// Which version of a document to read.
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DocumentVersionQueryDto {
    /// The version's number, from 1. The latest when left out.
    #[param(value_type = Option<u32>, minimum = 1)]
    pub version: Option<std::num::NonZeroU32>,
}

/// Which two versions of a document to compare.
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DocumentDiffQueryDto {
    /// The older version's number, from 1. The version before `to` when left out.
    #[param(value_type = Option<u32>, minimum = 1)]
    pub from: Option<std::num::NonZeroU32>,
    /// The newer version's number, from 1. The latest when left out.
    #[param(value_type = Option<u32>, minimum = 1)]
    pub to: Option<std::num::NonZeroU32>,
}

/// What changed between two versions of a document, block by block.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentDiff)]
pub struct DocumentDiffDto {
    /// The older version.
    pub from: DocumentVersionSummaryDto,
    /// The newer version.
    pub to: DocumentVersionSummaryDto,
    /// The blocks in reading order: the newer version's, with the removed ones where they were.
    pub blocks: Vec<DocumentDiffBlockDto>,
}

/// One block of a diff.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentDiffBlock)]
pub struct DocumentDiffBlockDto {
    pub change: DocumentBlockChangeDto,
    /// The block's key: the newer version's, or the older version's for a removed block.
    pub key: String,
    pub kind: DocumentBlockKindDto,
    /// The block's text: the newer version's, or the older version's for a removed block.
    pub text: String,
    /// The older version's block. Only for a changed block; `null` otherwise.
    #[serde(default)]
    #[schema(required = true)]
    pub old: Option<DocumentDiffSideDto>,
    /// The edit as a word diff. Only for a changed block whose two sides are text (not `mermaid`, `chart` or `frame`),
    /// each of at most 20,000 characters, when enough words stayed the same; `null` otherwise, so both texts are shown
    /// in full.
    #[serde(default)]
    #[schema(required = true)]
    pub words: Option<AuditTextDiffDto>,
}

/// The older version's side of a changed block.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentDiffSide)]
pub struct DocumentDiffSideDto {
    pub key: String,
    pub kind: DocumentBlockKindDto,
    pub text: String,
}

/// What happened to a block between the two versions. A removed block and an added one in the same stretch between
/// unchanged blocks are paired in order as `changed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = DocumentBlockChange)]
pub enum DocumentBlockChangeDto {
    Same,
    Added,
    Removed,
    Changed,
}

impl From<BlockChange> for DocumentBlockChangeDto {
    fn from(change: BlockChange) -> Self {
        match change {
            BlockChange::Same => Self::Same,
            BlockChange::Added => Self::Added,
            BlockChange::Removed => Self::Removed,
            BlockChange::Changed => Self::Changed,
        }
    }
}

impl From<BlockSide> for DocumentDiffSideDto {
    fn from(side: BlockSide) -> Self {
        Self {
            key: side.key.to_string(),
            kind: side.kind.into(),
            text: side.text,
        }
    }
}

impl From<DiffBlock> for DocumentDiffBlockDto {
    fn from(block: DiffBlock) -> Self {
        Self {
            change: block.change.into(),
            key: block.block.key.to_string(),
            kind: block.block.kind.into(),
            text: block.block.text,
            old: block.old.map(Into::into),
            words: block.words.map(Into::into),
        }
    }
}

/// The documents of an item.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentList)]
pub struct DocumentListDto {
    /// In number order, oldest first.
    pub documents: Vec<DocumentDto>,
}

/// A document of an item, named by its item's key and its number, as `k3x9a.d1`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Document)]
pub struct DocumentDto {
    /// The document's number within its item, given when it was published and never changed or reused.
    pub number: u32,
    /// Its versions, oldest first. Who made the document and when is the first version's.
    pub versions: Vec<DocumentVersionSummaryDto>,
    /// How many comments it has, replies included.
    pub comments: u32,
    /// How many of them were added at or after its latest version was published.
    pub new_comments: u32,
}

/// A version of a document without its source.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentVersionSummary)]
pub struct DocumentVersionSummaryDto {
    /// The version's number within its document, from 1.
    pub number: u32,
    pub title: String,
    /// Who published it. `null` only if they can't be found.
    pub created_by: Option<UserRefDto>,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When it was published, ready to show in the request's timezone: the time ("14:02") for today, else the date
    /// ("yesterday", "3 Nov").
    pub created_label: String,
    /// The run an agent published it in; `null` for a version a person published themselves.
    pub run_id: Option<Uuid>,
}

/// An image uploaded to an item.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentImage)]
pub struct DocumentImageDto {
    /// What a document's Markdown names it by: `image:` and the SHA-256 of its bytes, in 64 lowercase hex characters.
    pub address: String,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub content_type: String,
}

/// One version of a document, in full.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentVersion)]
pub struct DocumentVersionDto {
    /// The document it is a version of, with a summary of every version.
    pub document: DocumentDto,
    /// The version's number within its document, from 1.
    pub number: u32,
    pub title: String,
    /// The whole Markdown, exactly as published.
    pub source: String,
    /// Who published it. `null` only if they can't be found.
    pub created_by: Option<UserRefDto>,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When it was published, ready to show in the request's timezone.
    pub created_label: String,
    /// The run an agent published it in; `null` for a version a person published themselves.
    pub run_id: Option<Uuid>,
    /// The top-level blocks of the source, in source order.
    pub blocks: Vec<DocumentBlockDto>,
    /// The newest version of this document the signed-in person gave a verdict on, from the item's answered document
    /// reviews; `null` when they gave none. The verdict panel links to the changes since it.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema says
    // required.
    #[serde(default)]
    #[schema(required = true)]
    pub last_reviewed: Option<u32>,
}

/// A top-level block of a version's source.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentBlock)]
pub struct DocumentBlockDto {
    /// 12 hex characters of a hash of the block's text, with `-2`, `-3` for a repeat in the same version. A block
    /// whose text didn't change has the same key in the next version.
    pub key: String,
    pub kind: DocumentBlockKindDto,
    /// The block's slice of the source.
    pub text: String,
}

/// What a top-level block is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = DocumentBlockKind)]
pub enum DocumentBlockKindDto {
    Heading,
    Paragraph,
    List,
    Table,
    Code,
    /// A fenced code block whose info string starts with `mermaid`.
    Mermaid,
    /// A fenced code block whose info string starts with `chart`, checked at publish.
    Chart,
    /// A fenced code block whose info string starts with `html`, drawn live in a sandboxed frame.
    Frame,
    Quote,
    Rule,
    Html,
    /// A kind this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<BlockKind> for DocumentBlockKindDto {
    fn from(kind: BlockKind) -> Self {
        match kind {
            BlockKind::Heading => Self::Heading,
            BlockKind::Paragraph => Self::Paragraph,
            BlockKind::List => Self::List,
            BlockKind::Table => Self::Table,
            BlockKind::Code => Self::Code,
            BlockKind::Mermaid => Self::Mermaid,
            BlockKind::Chart => Self::Chart,
            BlockKind::Frame => Self::Frame,
            BlockKind::Quote => Self::Quote,
            BlockKind::Rule => Self::Rule,
            BlockKind::Html => Self::Html,
        }
    }
}

/// A comment to add on a document, on one of its blocks or on the whole of it.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AddDocumentCommentRequest)]
pub struct AddDocumentCommentDto {
    /// Markdown, trimmed, 1 to 20,000 characters. Line breaks are kept.
    pub body: String,
    /// The version the comment is made on, from 1. The latest when left out. `unknown_version` (field `version`) if
    /// the document has no such version.
    #[serde(default)]
    #[schema(value_type = Option<u32>, minimum = 1)]
    pub version: Option<std::num::NonZeroU32>,
    /// The key of a block of that version to comment on. The whole document when left out. `unknown_block` (field
    /// `block`) if the version has no block with that key.
    #[serde(default)]
    pub block: Option<String>,
}

impl AddDocumentCommentDto {
    /// The comment's text. Fails when it is blank or too long.
    pub fn to_body(&self) -> Result<CommentBody, ValidationError> {
        CommentBody::parse(&self.body)
    }
}

/// A reply to a comment on a document.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AddDocumentReplyRequest)]
pub struct AddDocumentReplyDto {
    /// Markdown, trimmed, 1 to 20,000 characters. Line breaks are kept.
    pub body: String,
}

impl AddDocumentReplyDto {
    /// The reply's text. Fails when it is blank or too long.
    pub fn to_body(&self) -> Result<CommentBody, ValidationError> {
        CommentBody::parse(&self.body)
    }
}

/// The comments of a document.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentCommentList)]
pub struct DocumentCommentListDto {
    /// Every comment in number order. Flat: a reply has the `reply_to` of its thread's root.
    pub comments: Vec<DocumentCommentDto>,
}

/// What adding a comment answers.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentCommentAdded)]
pub struct DocumentCommentAddedDto {
    /// The `number` of the comment just added.
    pub added: u32,
    /// Every comment of the document in number order, the new one included.
    pub comments: Vec<DocumentCommentDto>,
}

/// Which comments of a document to list.
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DocumentCommentsQueryDto {
    /// A version's number, from 1: only the threads (a root and all its replies) with a comment created at or after
    /// the time that version was published, whatever version the comment was made on. Every thread when left out.
    #[param(value_type = Option<u32>, minimum = 1)]
    pub since_version: Option<std::num::NonZeroU32>,
}

/// One comment on a document: a thread's root, or a reply in a root's thread. Never changed or deleted.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = DocumentComment)]
pub struct DocumentCommentDto {
    /// The comment's number within its document, given when it was added and never changed or reused. It is named by
    /// its document and this number, as `k3x9a.d1 c3`.
    pub number: u32,
    /// The number of the version it was made on. A reply's is the document's latest when it was posted.
    pub version: u32,
    /// The key of the block a root is on, in that version. `null` on a root on the whole document and on every reply.
    pub block: Option<String>,
    /// The number of the root of the thread a reply is in. `null` on a root.
    pub reply_to: Option<u32>,
    /// Markdown, as written.
    pub body: String,
    /// Who wrote it. `null` only if they can't be found.
    pub created_by: Option<UserRefDto>,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When it was added, ready to show in the request's timezone: the time ("14:02") for today, else the date
    /// ("yesterday", "3 Nov").
    pub created_label: String,
    /// The run an agent wrote it in; `null` for a comment a person wrote themselves.
    pub run_id: Option<Uuid>,
    /// On a root on a block: that block's text in the version the comment was made on, to quote it where the block
    /// isn't shown. `null` otherwise.
    pub block_text: Option<String>,
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use serde_json::json;

    use super::*;

    #[gtest]
    fn a_block_kind_a_later_server_added_reads_as_unknown_and_is_never_sent() {
        let block: DocumentBlockDto = serde_json::from_value(json!({ "key": "a1", "kind": "image", "text": "" }))
            .expect("a block of an unknown kind reads");

        expect_that!(block.kind, eq(DocumentBlockKindDto::Unknown));
        expect_that!(serde_json::to_value(DocumentBlockKindDto::Unknown), err(anything()));
    }
}
