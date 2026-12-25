import type { Metadata } from "next";
import { Suspense } from "react";
import { Keys } from "./keys";

export const metadata: Metadata = { title: "Virtual keys" };

export default function Page() {
  return (
    <Suspense>
      <Keys />
    </Suspense>
  );
}
