"use client";

import Link from "next/link";
import { FormError, PasswordField, SubmitButton, useSubmit } from "@/components/form";
import { Button } from "@/components/ui/button";
import { gw, request } from "@/lib/api";

export function ChangePasswordForm({ email, minLength, required }: { email: string; minLength: number; required: boolean }) {
  const form = useSubmit(async (data) => {
    if (data.get("next") !== data.get("repeat")) throw new Error("The two new passwords don't match.");
    await gw("/auth/change-password", { method: "POST", body: { current_password: data.get("current"), new_password: data.get("next") } });
    location.assign("/dashboard");
  });
  return (
    <form onSubmit={form.onSubmit} className="grid gap-5">
      <input type="text" name="email" value={email} autoComplete="username" readOnly hidden />
      <PasswordField label={required ? "Temporary password" : "Current password"} name="current" autoComplete="current-password" required autoFocus />
      <PasswordField label="New password" name="next" autoComplete="new-password" required hint={`At least ${minLength} characters. A few unrelated words work well.`} />
      <PasswordField label="Repeat new password" name="repeat" autoComplete="new-password" required />
      <FormError>{form.error}</FormError>
      <SubmitButton pending={form.pending} size="lg">
        Change password
      </SubmitButton>
      {required ? (
        <Button type="button" variant="ghost" onClick={() => request("/api/auth/logout", { method: "POST" }).then(() => location.assign("/login"))}>
          Sign out
        </Button>
      ) : (
        <Button asChild variant="ghost">
          <Link href="/dashboard">Cancel</Link>
        </Button>
      )}
    </form>
  );
}
