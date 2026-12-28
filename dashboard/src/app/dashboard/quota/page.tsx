import type { Metadata } from "next";
import { Quota } from "./quota";

export const metadata: Metadata = { title: "Account limits" };

export default function Page() {
  return <Quota />;
}
