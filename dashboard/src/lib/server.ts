import "server-only";
import { cookies } from "next/headers";
import { redirect } from "next/navigation";
import type { NextRequest } from "next/server";
import type { Me } from "./types";

const GATEWAY = (process.env.GATEWAY_URL ?? "http://localhost:20128").replace(/\/+$/, "");

export const SESSION_COOKIE = "keiko_session";
export const SSO_COOKIE = "keiko_sso";

/** Gateway sessions last 12 hours (`issue_jwt`), so the cookie does too. */
const SESSION_SECONDS = 12 * 3600;

export function cookieOptions(maxAge = SESSION_SECONDS) {
  return {
    httpOnly: true,
    sameSite: "lax" as const,
    secure: process.env.KEIKO_COOKIE_SECURE !== "false",
    path: "/",
    maxAge,
  };
}

/**
 * The visitor's IP, or null when it can't be trusted. A browser can send its own
 * `X-Forwarded-For`, and Next.js keeps it as is, so the header only counts when
 * `KEIKO_TRUST_PROXY=true` says a reverse proxy in front of the dashboard adds it.
 * The last entry is the one that proxy added.
 */
export function clientIp(client?: Headers) {
  if (process.env.KEIKO_TRUST_PROXY !== "true") return null;
  return client?.get("x-forwarded-for")?.split(",").at(-1)?.trim() || null;
}

/** Calls the admin API. `path` starts after `/admin/api`. */
export function gateway(path: string, init: RequestInit & { token?: string; client?: Headers } = {}) {
  const { token, client, ...rest } = init;
  const headers = new Headers(rest.headers);
  if (token) headers.set("authorization", `Bearer ${token}`);
  const ip = clientIp(client);
  if (ip) headers.set("x-forwarded-for", ip);
  if (process.env.KEIKO_PROXY_SECRET) headers.set("x-keiko-proxy-secret", process.env.KEIKO_PROXY_SECRET);
  return fetch(`${GATEWAY}/admin/api${path}`, { ...rest, headers, cache: "no-store" });
}

export function gatewayDown() {
  return Response.json({ error: { message: "The gateway is not reachable.", code: "gateway_unreachable" } }, { status: 502 });
}

/**
 * CSRF guard for state-changing requests. A foreign Origin is refused. Recent Chromium
 * leaves Origin off same-origin requests, so without it the browser's own
 * `Sec-Fetch-Site`, which page scripts can't set, has to say `same-origin`.
 */
export function sameOrigin(req: NextRequest) {
  const origin = req.headers.get("origin");
  if (origin === null) return req.headers.get("sec-fetch-site") === "same-origin";
  const host = req.headers.get("x-forwarded-host") ?? req.headers.get("host");
  try {
    return new URL(origin).host === host;
  } catch {
    return false;
  }
}

export function forbiddenOrigin() {
  return Response.json({ error: { message: "Cross-origin request refused.", code: "bad_origin" } }, { status: 403 });
}

/** Signed-in user for server components. Redirects when there is no valid session. */
export async function requireMe({ allowPasswordChange = false } = {}): Promise<{ me: Me; token: string }> {
  const token = (await cookies()).get(SESSION_COOKIE)?.value;
  if (!token) redirect("/login");
  const res = await gateway("/auth/me", { token });
  if (res.status === 401) redirect("/login?reason=expired");
  if (!res.ok) throw new Error(`Gateway answered ${res.status}`);
  const me = (await res.json()) as Me;
  if (me.must_change_password && !allowPasswordChange) redirect("/change-password");
  return { me, token };
}
