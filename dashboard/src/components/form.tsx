"use client";

import { cn } from "cn";
import { ChevronDown, CircleAlert, Eye, EyeOff, LoaderCircle } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";

type FieldProps = { label: ReactNode; hint?: ReactNode; className?: string };

function Frame({ id, label, hint, className, children }: FieldProps & { id: string; children: ReactNode }) {
  return (
    <div className={cn("grid content-start gap-2", className)}>
      <Label htmlFor={id}>{label}</Label>
      {children}
      {hint && (
        <p id={`${id}-hint`} className="text-xs text-pretty text-muted-foreground">
          {hint}
        </p>
      )}
    </div>
  );
}

export function TextField({ label, hint, className, ...props }: FieldProps & React.ComponentProps<"input">) {
  const id = useId();
  return (
    <Frame {...{ id, label, hint, className }}>
      <Input id={id} aria-describedby={hint ? `${id}-hint` : undefined} {...props} />
    </Frame>
  );
}

export function PasswordField({ label, hint, className, ...props }: FieldProps & Omit<React.ComponentProps<"input">, "type">) {
  const id = useId();
  const [shown, setShown] = useState(false);
  return (
    <Frame {...{ id, label, hint, className }}>
      <div className="relative">
        <Input id={id} type={shown ? "text" : "password"} aria-describedby={hint ? `${id}-hint` : undefined} className="pe-10" {...props} />
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          className="absolute end-0.5 top-0.5 text-muted-foreground"
          aria-label={shown ? "Hide password" : "Show password"}
          onClick={() => setShown(!shown)}
        >
          {shown ? <EyeOff /> : <Eye />}
        </Button>
      </div>
    </Frame>
  );
}

export function AreaField({ label, hint, className, ...props }: FieldProps & React.ComponentProps<"textarea">) {
  const id = useId();
  return (
    <Frame {...{ id, label, hint, className }}>
      <Textarea id={id} aria-describedby={hint ? `${id}-hint` : undefined} spellCheck={false} {...props} className="font-mono text-xs md:text-xs" />
    </Frame>
  );
}

export function SelectInput({ className, children, ...props }: React.ComponentProps<"select">) {
  return (
    <div className={cn("relative", className)}>
      <select
        {...props}
        className="h-9 w-full appearance-none truncate rounded-md border border-input bg-background ps-3 pe-8 text-base outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-50 md:text-sm"
      >
        {children}
      </select>
      <ChevronDown aria-hidden className="pointer-events-none absolute end-2.5 top-2.5 size-4 text-muted-foreground" />
    </div>
  );
}

export function SelectField({ label, hint, className, ...props }: FieldProps & React.ComponentProps<"select">) {
  const id = useId();
  return (
    <Frame {...{ id, label, hint, className }}>
      <SelectInput id={id} aria-describedby={hint ? `${id}-hint` : undefined} {...props} />
    </Frame>
  );
}

export function SwitchField({ label, hint, className, ...props }: FieldProps & React.ComponentProps<typeof Switch>) {
  const id = useId();
  return (
    <div className={cn("flex items-start justify-between gap-6", className)}>
      <div className="grid gap-1.5">
        <Label htmlFor={id}>{label}</Label>
        {hint && (
          <p id={`${id}-hint`} className="text-xs text-pretty text-muted-foreground">
            {hint}
          </p>
        )}
      </div>
      <Switch id={id} aria-describedby={hint ? `${id}-hint` : undefined} {...props} />
    </div>
  );
}

export function FormError({ children }: { children: ReactNode }) {
  return (
    <p role="alert" className="flex items-start gap-2 text-sm text-destructive empty:hidden">
      {children && (
        <>
          <CircleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
          <span className="min-w-0 break-words">{children}</span>
        </>
      )}
    </p>
  );
}

export function SubmitButton({ pending, children, ...props }: React.ComponentProps<typeof Button> & { pending: boolean }) {
  return (
    <Button type="submit" disabled={pending} {...props}>
      {pending && <LoaderCircle aria-hidden className="animate-spin" />}
      {children}
    </Button>
  );
}

/** Runs an async submit, tracking pending state and the error to show next to the form. */
export function useSubmit(run: (data: FormData) => Promise<unknown>) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const onSubmit = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const data = new FormData(e.currentTarget);
    setPending(true);
    setError(undefined);
    try {
      await run(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setPending(false);
    }
  };
  return { pending, error, onSubmit };
}

type FormDialogProps = {
  title: string;
  description?: ReactNode;
  submit: string;
  onSubmit: (data: FormData) => Promise<unknown>;
  onClose: () => void;
  children: ReactNode;
};

/** Mount it to open it. Closes itself once `onSubmit` resolves. */
export function FormDialog({ title, description, submit, onSubmit, onClose, children }: FormDialogProps) {
  const form = useSubmit(async (data) => {
    await onSubmit(data);
    onClose();
  });
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-xl" {...(!description && { "aria-describedby": undefined })}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          {description && <DialogDescription>{description}</DialogDescription>}
        </DialogHeader>
        <form onSubmit={form.onSubmit} className="grid gap-5 pt-2">
          {children}
          <FormError>{form.error}</FormError>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              Cancel
            </Button>
            <SubmitButton pending={form.pending}>{submit}</SubmitButton>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export type Confirmation = { title: string; body: ReactNode; action: string; run: () => Promise<unknown> };

/** Confirms a destructive action. Stays open and shows the error if it fails. */
export function ConfirmDialog({ confirm, onClose }: { confirm: Confirmation; onClose: () => void }) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  return (
    <AlertDialog open onOpenChange={(open) => !open && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{confirm.title}</AlertDialogTitle>
          <AlertDialogDescription>{confirm.body}</AlertDialogDescription>
        </AlertDialogHeader>
        <FormError>{error}</FormError>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <Button
            variant="destructive"
            disabled={pending}
            onClick={async () => {
              setPending(true);
              try {
                await confirm.run();
                onClose();
              } catch (e) {
                setError(e instanceof Error ? e.message : String(e));
                setPending(false);
              }
            }}
          >
            {confirm.action}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
