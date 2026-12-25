import type { Metadata } from "next";
import { cookies } from "next/headers";
import { redirect } from "next/navigation";
import { AuthFrame } from "@/components/auth-frame";
import { gateway, SESSION_COOKIE } from "@/lib/server";
import { LoginForm } from "./login-form";

export const metadata: Metadata = { title: "Sign in" };

const reasons: Record<string, string> = {
  expired: "Your session has ended. Sign in again to continue.",
  sso: "Single sign-on isn't available right now. Sign in with your password.",
};

export default async function LoginPage({ searchParams }: { searchParams: Promise<{ next?: string; reason?: string }> }) {
  const { next, reason } = await searchParams;
  const target = next && /^\/dashboard(?=[/?]|$)/.test(next) ? next : "/dashboard";
  const token = (await cookies()).get(SESSION_COOKIE)?.value;
  if (token && (await gateway("/auth/me", { token }).catch(() => null))?.ok) redirect(target);
  const sso = await gateway("/auth/oidc/config")
    .then((r) => r.json())
    .then((c) => c.enabled === true)
    .catch(() => false);
  return (
    <AuthFrame title="Sign in to the gateway" intro="Trace every model request, control who can send them and see what they cost.">
      <LoginForm next={target} sso={sso} notice={reason ? reasons[reason] : undefined} />
    </AuthFrame>
  );
}
