import type { Metadata } from "next";
import { Suspense } from "react";
import { Budgets } from "./budgets";

export const metadata: Metadata = { title: "Budgets" };

export default function Page() {
  return (
    <Suspense>
      <Budgets />
    </Suspense>
  );
}
