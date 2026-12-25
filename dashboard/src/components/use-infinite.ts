"use client";

import { useInfiniteQuery } from "@tanstack/react-query";
import { type ApiError, gw } from "@/lib/api";

/** Pages through a newest-first endpoint with its `before` cursor. */
export function useOlder<T extends { created_at: string }>(path: string, size: number, refetchInterval: number | false = false) {
  const sep = path.includes("?") ? "&" : "?";
  const query = useInfiniteQuery<T[], ApiError, T[], string[], string | undefined>({
    queryKey: [path, "older"],
    queryFn: ({ pageParam }) => gw<T[]>(`${path}${sep}limit=${size}${pageParam ? `&before=${encodeURIComponent(pageParam)}` : ""}`),
    initialPageParam: undefined,
    getNextPageParam: (last) => (last.length < size ? undefined : last.at(-1)?.created_at),
    select: (d) => d.pages.flat(),
    refetchInterval,
  });
  return query;
}
