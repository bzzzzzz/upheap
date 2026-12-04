import { useQuery } from "@tanstack/react-query";
import { api, unwrap, type HeapRef } from "../client";
import { apiKey, heapPath } from "./keys";

const DOCUMENT = "/api/v1/teams/{team}/heaps/{heap}/items/{item}/documents/{document}";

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
