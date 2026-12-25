import { cookies } from "next/headers";
import type { NextRequest } from "next/server";
import { cookieOptions, forbiddenOrigin, gateway, gatewayDown, sameOrigin, SESSION_COOKIE } from "@/lib/server";

/** Signs in and keeps the token in an httpOnly cookie; the browser never sees it. */
export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return forbiddenOrigin();
  let res: Response;
  try {
    res = await gateway("/auth/login", {
      method: "POST",
      body: await req.text(),
      headers: { "content-type": "application/json" },
      client: req.headers,
    });
  } catch {
    return gatewayDown();
  }
  if (!res.ok) {
    const retry = res.headers.get("retry-after");
    return new Response(res.body, {
      status: res.status,
      headers: { "content-type": res.headers.get("content-type") ?? "text/plain", ...(retry && { "retry-after": retry }) },
    });
  }
  const { token, user } = await res.json();
  (await cookies()).set(SESSION_COOKIE, token, cookieOptions());
  return Response.json({ must_change_password: user.must_change_password });
}
