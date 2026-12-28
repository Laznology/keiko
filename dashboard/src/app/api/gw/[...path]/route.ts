import type { NextRequest } from "next/server";
import { forbiddenOrigin, gateway, gatewayDown, sameOrigin, SESSION_COOKIE } from "@/lib/server";

/**
 * Forwards `/api/gw/*` to the gateway admin API with the session cookie as bearer token.
 * The raw pathname is forwarded because model ids contain encoded slashes.
 */
async function forward(req: NextRequest) {
  const path = req.nextUrl.pathname.slice("/api/gw".length);
  if (/^\/auth\/(login|oidc)/.test(path)) return Response.json({ error: { message: "Not found" } }, { status: 404 });
  const read = req.method === "GET";
  if (!read && !sameOrigin(req)) return forbiddenOrigin();
  const token = req.cookies.get(SESSION_COOKIE)?.value;
  if (!token) return Response.json({ error: { message: "Not signed in", code: "unauthorized" } }, { status: 401 });
  try {
    const res = await gateway(path + req.nextUrl.search, {
      method: req.method,
      token,
      client: req.headers,
      body: read ? undefined : await req.text(),
      headers: read ? undefined : { "content-type": "application/json" },
    });
    const headers = new Headers({ "content-type": res.headers.get("content-type") ?? "application/json", "cache-control": "no-store" });
    for (const name of ["retry-after", "x-keiko-trace-id", "x-keiko-provider", "x-keiko-model"]) {
      const value = res.headers.get(name);
      if (value) headers.set(name, value);
    }
    return new Response(res.body, { status: res.status, headers });
  } catch {
    return gatewayDown();
  }
}

export { forward as GET, forward as POST, forward as PUT, forward as PATCH, forward as DELETE };
