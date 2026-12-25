"use client";

import { useMutation, useQuery, useQueryClient, type UseQueryOptions } from "@tanstack/react-query";
import { toast } from "sonner";

const messages: Record<string, string> = {
  invalid_credentials: "Email or password is incorrect.",
  password_too_short: "That password is too short.",
  password_too_long: "That password is too long. Keep it under 256 characters.",
  password_common: "That password is too easy to guess. Try a few unrelated words.",
  password_has_email: "The password can't contain your email address.",
  password_reused: "You've used that password before. Choose a new one.",
  password_wrong: "Your current password is incorrect.",
  oauth_no_code: "That address has no sign-in code. Copy the whole address, starting with http://localhost:1455.",
  oauth_denied: "The sign-in was cancelled, or OpenAI refused it. Open the sign-in page and try again.",
  oauth_state_mismatch: "That address is from an earlier attempt. Open the sign-in page again and paste the new address.",
  oauth_flow_expired: "This attempt has expired. Close this window and start again.",
  oauth_exchange_failed: "OpenAI refused the code. Each code works once and only for a few minutes, so open the sign-in page again.",
  oauth_unreachable: "The gateway can't reach OpenAI. Check its internet access.",
};

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code?: string,
  ) {
    super(message);
  }
}

function lockedMessage(res: Response) {
  const minutes = Math.ceil(Number(res.headers.get("retry-after") ?? 60) / 60);
  return `Too many failed attempts. Try again in ${minutes} ${minutes === 1 ? "minute" : "minutes"}.`;
}

/** JSON request to a dashboard route. Throws {@link ApiError} with a readable message. */
export async function request<T>(url: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
  const res = await fetch(url, {
    method: init.method ?? "GET",
    headers: init.body === undefined ? undefined : { "content-type": "application/json" },
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  }).catch(() => {
    throw new ApiError("Can't reach the dashboard server. Check your connection.", 0);
  });
  if (res.ok) return res.json();
  const text = await res.text();
  let error: { message?: string; code?: string } = {};
  try {
    error = JSON.parse(text).error ?? {};
  } catch {
    error.message = text;
  }
  const message = error.code === "locked" ? lockedMessage(res) : (messages[error.code ?? ""] ?? error.message);
  throw new ApiError(message || `Request failed (${res.status})`, res.status, error.code);
}

/** Request to the gateway admin API. A lost session sends the user to sign in. */
export async function gw<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  try {
    return await request<T>(`/api/gw${path}`, init);
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) {
      location.assign(`/login?reason=expired&next=${encodeURIComponent(location.pathname + location.search)}`);
    }
    if (e instanceof ApiError && e.code === "password_change_required") location.assign("/change-password");
    throw e;
  }
}

/** Reads an admin endpoint. The path is the cache key. */
export function useGet<T>(path: string, options?: Omit<UseQueryOptions<T, ApiError>, "queryKey" | "queryFn">) {
  return useQuery<T, ApiError>({ queryKey: [path], queryFn: () => gw<T>(path), ...options });
}

export type Send = { method?: "POST" | "PUT" | "PATCH" | "DELETE"; path: string; body?: unknown; done?: string };

/** Changes something on the gateway, then refreshes every visible query. */
export function useSend<R = unknown>({ silent = false } = {}) {
  const client = useQueryClient();
  return useMutation<R, ApiError, Send>({
    mutationFn: ({ method = "POST", path, body }) => gw<R>(path, { method, body }),
    onSuccess: (_, { done }) => {
      if (done) toast.success(done);
      return client.invalidateQueries();
    },
    onError: (e) => {
      if (!silent) toast.error(e.message);
    },
  });
}

/** Query string from the filled-in values only. */
export function qs(params: Record<string, string | number | boolean | null | undefined>) {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== null && v !== "") q.set(k, String(v));
  const s = q.toString();
  return s && `?${s}`;
}
