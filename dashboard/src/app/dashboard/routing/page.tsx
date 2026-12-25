import type { Metadata } from "next";
import { Suspense } from "react";
import { Routing } from "./routing";

export const metadata: Metadata = { title: "Routing" };

export default function Page() {
  return (
    <Suspense>
      <Routing />
    </Suspense>
  );
}
