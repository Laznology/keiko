import { cookies } from "next/headers";
import type { NextRequest } from "next/server";
import { cookieOptions, gateway, SSO_COOKIE } from "@/lib/server";

/** Starts OIDC sign-in: asks the gateway for the IdP URL and forwards the browser there. */
export async function GET(req: NextRequest) {
  const res = await gateway("/auth/oidc/login", { redirect: "manual", client: req.headers }).catch(() => null);
  const location = res?.headers.get("location");
  if (!location) return new Response(null, { status: 303, headers: { location: "/login?reason=sso" } });
  (await cookies()).set(SSO_COOKIE, "1", cookieOptions(600));
  return new Response(null, { status: 303, headers: { location } });
}
