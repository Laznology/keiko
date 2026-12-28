import { NextResponse, type NextRequest } from "next/server";

/**
 * Sends visitors without a session cookie to sign in and sets a nonce-based CSP.
 * The cookie is only checked for presence here; the gateway validates it on every call.
 */
export function proxy(req: NextRequest) {
  const { pathname, search } = req.nextUrl;
  if (pathname.startsWith("/dashboard") && !req.cookies.has("keiko_session")) {
    const url = new URL("/login", req.url);
    if (pathname !== "/dashboard" || search) url.searchParams.set("next", pathname + search);
    return NextResponse.redirect(url);
  }
  const nonce = btoa(crypto.randomUUID());
  const dev = process.env.NODE_ENV === "development";
  const csp = [
    "default-src 'self'",
    `script-src 'self' 'nonce-${nonce}' 'strict-dynamic'${dev ? " 'unsafe-eval'" : ""}`,
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data:",
    "font-src 'self' data:",
    `connect-src 'self'${dev ? " ws:" : ""}`,
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; ");
  const headers = new Headers(req.headers);
  headers.set("content-security-policy", csp);
  const res = NextResponse.next({ request: { headers } });
  res.headers.set("content-security-policy", csp);
  return res;
}

export const config = { matcher: ["/((?!api/|_next/static|_next/image|icon.svg).*)"] };
