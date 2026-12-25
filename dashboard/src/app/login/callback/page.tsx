"use client";

import Link from "next/link";
import { useEffect, useRef, useState } from "react";
import { AuthFrame } from "@/components/auth-frame";
import { Button } from "@/components/ui/button";
import { request } from "@/lib/api";

/** Landing page after OIDC. The gateway puts the token in the URL fragment. */
export default function SsoCallback() {
  const [failed, setFailed] = useState(false);
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    const token = new URLSearchParams(location.hash.slice(1)).get("token");
    history.replaceState(null, "", location.pathname);
    request("/api/auth/session", { method: "POST", body: { token } }).then(
      () => location.replace("/dashboard"),
      () => setFailed(true),
    );
  }, []);
  return failed ? (
    <AuthFrame title="Sign-in didn't finish" intro="The sign-in link expired or was opened in a different browser. Start again from the sign-in page.">
      <Button asChild size="lg">
        <Link href="/login">Back to sign in</Link>
      </Button>
    </AuthFrame>
  ) : (
    <AuthFrame title="Signing you in" intro="This takes a moment.">
      <span role="status" className="sr-only">
        Signing you in
      </span>
    </AuthFrame>
  );
}
