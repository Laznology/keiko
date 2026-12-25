import type { Metadata } from "next";
import { Suspense } from "react";
import { Mcp } from "./mcp";

export const metadata: Metadata = { title: "MCP gateway" };

export default function Page() {
  return (
    <Suspense>
      <Mcp />
    </Suspense>
  );
}
