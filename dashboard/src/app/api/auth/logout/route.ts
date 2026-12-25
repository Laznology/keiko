import { cookies } from "next/headers";
import type { NextRequest } from "next/server";
import { forbiddenOrigin, sameOrigin, SESSION_COOKIE } from "@/lib/server";

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return forbiddenOrigin();
  (await cookies()).delete(SESSION_COOKIE);
  return Response.json({ ok: true });
}
