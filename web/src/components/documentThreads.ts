import type { DocumentBlock, DocumentComment } from "../api/schema";

/** A root comment and the replies in its thread, in number order. */
export type Thread = { root: DocumentComment; replies: DocumentComment[] };

/** The threads on one block of the shown version. */
export type BlockThreads = { block: DocumentBlock; threads: Thread[] };

/** Where each thread of a document shows, for the version whose blocks are `blocks`. */
export type PlacedThreads = {
  /** Roots on the whole document, whatever version they were made on. */
  onDocument: Thread[];
  /** Threads on a block the shown version has, whatever version they were made on, in the version's block order. */
  onBlocks: BlockThreads[];
  /** Roots on a block the shown version doesn't have, in number order. */
  onOtherVersions: Thread[];
};

/**
 * Sorts the comments of a document into threads and says where each shows for a version with `blocks`: on the document,
 * on a block of the version by its key, or among the other versions' (ux.md, Documents). `comments` are the server's
 * flat list in number order; a reply names its thread's root.
 */
export function placeThreads(comments: DocumentComment[], blocks: DocumentBlock[]): PlacedThreads {
  const replies = new Map<number, DocumentComment[]>();
  for (const comment of comments) {
    if (comment.reply_to != null) replies.set(comment.reply_to, [...(replies.get(comment.reply_to) ?? []), comment]);
  }
  const threads = comments
    .filter((comment) => comment.reply_to == null)
    .map((root): Thread => ({ root, replies: replies.get(root.number) ?? [] }));
  const keys = new Set(blocks.map((block) => block.key));
  return {
    onDocument: threads.filter((thread) => thread.root.block == null),
    onBlocks: blocks.map((block) => ({
      block,
      threads: threads.filter((thread) => thread.root.block === block.key),
    })),
    onOtherVersions: threads.filter((thread) => thread.root.block != null && !keys.has(thread.root.block)),
  };
}

/** How many comments, replies included, the threads hold. */
export const commentCount = (threads: Thread[]) => threads.reduce((sum, thread) => sum + 1 + thread.replies.length, 0);
