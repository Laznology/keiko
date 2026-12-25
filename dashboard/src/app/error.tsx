"use client";

import { Button } from "@/components/ui/button";

export default function ErrorPage({ reset }: { error: Error; reset: () => void }) {
  return (
    <main className="grid min-h-dvh place-content-center justify-items-center gap-4 p-6 text-center">
      <h1 className="text-xl font-medium">The gateway isn&apos;t responding</h1>
      <p className="max-w-sm text-muted-foreground">Check that the gateway is running and that GATEWAY_URL points to it, then try again.</p>
      <Button onClick={() => reset()}>Try again</Button>
    </main>
  );
}
