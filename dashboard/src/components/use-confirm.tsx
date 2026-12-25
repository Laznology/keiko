"use client";

import { useState } from "react";
import { ConfirmDialog, type Confirmation } from "@/components/form";

/** Returns the dialog to render and a function that asks for confirmation. */
export function useConfirm() {
  const [confirm, setConfirm] = useState<Confirmation>();
  return [confirm && <ConfirmDialog confirm={confirm} onClose={() => setConfirm(undefined)} />, setConfirm] as const;
}
