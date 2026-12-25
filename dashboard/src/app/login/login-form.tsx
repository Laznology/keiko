"use client";

import { FormError, PasswordField, SubmitButton, TextField, useSubmit } from "@/components/form";
import { Button } from "@/components/ui/button";
import { request } from "@/lib/api";

export function LoginForm({ next, sso, notice }: { next: string; sso: boolean; notice?: string }) {
  const form = useSubmit(async (data) => {
    const r = await request<{ must_change_password: boolean }>("/api/auth/login", {
      method: "POST",
      body: { email: data.get("email"), password: data.get("password") },
    });
    location.assign(r.must_change_password ? "/change-password" : next);
  });
  return (
    <div className="grid gap-6">
      {notice && (
        <p role="status" className="rounded-md border bg-card px-3 py-2.5 text-pretty">
          {notice}
        </p>
      )}
      <form onSubmit={form.onSubmit} className="grid gap-5">
        <TextField label="Email" name="email" type="email" autoComplete="username" required autoFocus />
        <PasswordField label="Password" name="password" autoComplete="current-password" required />
        <FormError>{form.error}</FormError>
        <SubmitButton pending={form.pending} size="lg">
          Sign in
        </SubmitButton>
      </form>
      {sso && (
        <Button asChild variant="outline" size="lg">
          <a href="/api/auth/sso">Continue with single sign-on</a>
        </Button>
      )}
      <p className="text-xs text-pretty text-muted-foreground">Forgot your password? Ask an administrator to reset it.</p>
    </div>
  );
}
