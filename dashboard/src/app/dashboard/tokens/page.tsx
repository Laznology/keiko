import type { Metadata } from "next";
import { Suspense } from "react";
import { Tokens } from "./tokens";

export const metadata: Metadata = { title: "Token calculator" };

export default function Page() {
  return (
    <Suspense>
      <Tokens />
    </Suspense>
  );
}
