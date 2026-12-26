import type { Metadata } from "next";
import { Suspense } from "react";
import { Docs } from "./docs";

export const metadata: Metadata = { title: "API docs" };

export default function Page() {
  return (
    <Suspense>
      <Docs />
    </Suspense>
  );
}
