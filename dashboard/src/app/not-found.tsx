import Link from "next/link";
import { Button } from "@/components/ui/button";

export default function NotFound() {
  return (
    <main className="grid min-h-dvh place-content-center justify-items-center gap-4 p-6 text-center">
      <h1 className="text-xl font-medium">Page not found</h1>
      <p className="text-muted-foreground">The address may be wrong, or the page has moved.</p>
      <Button asChild>
        <Link href="/dashboard">Go to overview</Link>
      </Button>
    </main>
  );
}
