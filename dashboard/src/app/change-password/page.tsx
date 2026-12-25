import type { Metadata } from "next";
import { AuthFrame } from "@/components/auth-frame";
import { requireMe } from "@/lib/server";
import { ChangePasswordForm } from "./change-password-form";

export const metadata: Metadata = { title: "Change password" };

export default async function ChangePasswordPage() {
  const { me } = await requireMe({ allowPasswordChange: true });
  return (
    <AuthFrame
      title={me.must_change_password ? "Choose your own password" : "Change password"}
      intro={me.must_change_password ? "You signed in with a temporary password. Replace it to continue." : `Signed in as ${me.email}.`}
    >
      <ChangePasswordForm email={me.email} minLength={me.password_min_length} required={me.must_change_password} />
    </AuthFrame>
  );
}
