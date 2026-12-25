import { cookies } from "next/headers";
import type { NextRequest } from "next/server";
import { cookieOptions, forbiddenOrigin, gateway, gatewayDown, sameOrigin, SESSION_COOKIE, SSO_COOKIE } from "@/lib/server";

/**
 * Stores the token the gateway hands over after OIDC. Requires the cookie set by
 * `/api/auth/sso`, so a link carrying someone else's token cannot sign a visitor in.
 */
export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return forbiddenOrigin();
  const jar = await cookies();
  const { token } = await req.json().catch(() => ({ token: null }));
  if (!jar.has(SSO_COOKIE) || typeof token !== "string") {
    return Response.json({ error: { message: "Sign-in was not started from this browser.", code: "sso_not_started" } }, { status: 400 });
  }
  jar.delete(SSO_COOKIE);
  const res = await gateway("/auth/me", { token }).catch(() => null);
  if (!res) return gatewayDown();
  if (!res.ok) return Response.json({ error: { message: "The session is not valid.", code: "sso_invalid" } }, { status: 401 });
  jar.set(SESSION_COOKIE, token, cookieOptions());
  return Response.json({ ok: true });
}
