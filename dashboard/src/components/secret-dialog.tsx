"use client";

import { CopyButton } from "@/components/data";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";

/** Shows a value the gateway returns only once. Closes only through its button. */
export function SecretDialog({ title, body, secret, onClose }: { title: string; body: string; secret: string; onClose: () => void }) {
  return (
    <Dialog open>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{body}</DialogDescription>
        </DialogHeader>
        <p className="rounded-md border bg-card p-3 font-mono text-xs break-all select-all">{secret}</p>
        <DialogFooter>
          <CopyButton text={secret} />
          <Button size="sm" onClick={onClose}>
            I&apos;ve saved it
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
