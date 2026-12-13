import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api, unwrap, type HeapRef } from "../client";
import type { AddDocumentCommentRequest, DocumentCommentAdded } from "../schema";
import { apiKey, heapPath, itemKey } from "./keys";

const DOCUMENT = "/api/v1/teams/{team}/heaps/{heap}/items/{item}/documents/{document}";
const DIFF = "/api/v1/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/diff";
const COMMENTS = "/api/v1/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments";
const REPLIES = "/api/v1/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments/{comment}/replies";

/**
 * Version `version` of document `number` of the item `key`, or its latest, in full: its source and its blocks, with a
 * summary of every version of the document.
 */
export function useDocumentVersion(heap: HeapRef, key: string, number: number, version?: number) {
  const path = { ...heapPath(heap), item: key, document: String(number) };
  const query = version === undefined ? undefined : { version };
  return useQuery({
    queryKey: apiKey(DOCUMENT, { path, query }),
    queryFn: async () => unwrap(await api.GET(DOCUMENT, { params: { path, query } })),
  });
}

/**
 * What changed in document `number` of the item `key` from version `from` to version `to` (the latest when `to` is
 * left out), block by block. Read only while `from` is given.
 */
export function useDocumentDiff(heap: HeapRef, key: string, number: number, from?: number, to?: number) {
  const path = { ...heapPath(heap), item: key, document: String(number) };
  const query = { from, to };
  return useQuery({
    queryKey: apiKey(DIFF, { path, query }),
    queryFn: async () => unwrap(await api.GET(DIFF, { params: { path, query } })),
    enabled: from !== undefined,
  });
}

const commentsPath = (heap: HeapRef, key: string, number: number) => ({
  ...heapPath(heap),
  item: key,
  document: String(number),
});

/** Every comment of document `number` of the item `key`, in number order, replies included. */
export function useDocumentComments(heap: HeapRef, key: string, number: number) {
  const path = commentsPath(heap, key, number);
  return useQuery({
    queryKey: apiKey(COMMENTS, { path }),
    queryFn: async () => unwrap(await api.GET(COMMENTS, { params: { path } })),
  });
}

/**
 * What a comment write does on success: the list the server answered with goes into the comments' cache, and the item
 * is fetched again, since its documents carry the comment counts. A comment changes neither the item nor the document.
 */
function useCommentsWritten(heap: HeapRef, key: string, number: number) {
  const queryClient = useQueryClient();
  return (answer: DocumentCommentAdded) => {
    queryClient.setQueryData(apiKey(COMMENTS, { path: commentsPath(heap, key, number) }), {
      comments: answer.comments,
    });
    void queryClient.invalidateQueries({ queryKey: itemKey(heap, key) });
  };
}

/** Adds a comment to a document, on the whole of it or on a block of `version`. Not optimistic. */
export function useAddDocumentComment(heap: HeapRef, key: string, number: number) {
  const written = useCommentsWritten(heap, key, number);
  return useMutation({
    mutationFn: async (body: AddDocumentCommentRequest) =>
      unwrap(await api.POST(COMMENTS, { params: { path: commentsPath(heap, key, number) }, body })),
    onSuccess: written,
  });
}

/** Adds a reply to the thread of comment `comment`. Not optimistic. */
export function useAddDocumentReply(heap: HeapRef, key: string, number: number) {
  const written = useCommentsWritten(heap, key, number);
  return useMutation({
    mutationFn: async ({ comment, body }: { comment: number; body: string }) =>
      unwrap(
        await api.POST(REPLIES, {
          params: { path: { ...commentsPath(heap, key, number), comment: String(comment) } },
          body: { body },
        }),
      ),
    onSuccess: written,
  });
}
