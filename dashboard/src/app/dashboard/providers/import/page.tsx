import type { Metadata } from "next";
import { Import9router } from "./import-9router";

export const metadata: Metadata = { title: "Import from 9router" };

export default function Page() {
  return <Import9router />;
}
