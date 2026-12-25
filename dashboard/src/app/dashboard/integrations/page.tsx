import type { Metadata } from "next";
import { Suspense } from "react";
import { Integrations } from "./integrations";

export const metadata: Metadata = { title: "Integrations" };

export default function Page() {
  return (
    <Suspense>
      <Integrations />
    </Suspense>
  );
}
