"use client";

import { useState } from "react";
import { toast } from "sonner";
import { FormDialog, PasswordField, SelectField, TextField } from "@/components/form";
import { useSend } from "@/lib/api";

export function CustomProviderImport({ onClose, onImported }: { onClose: () => void; onImported?: (id: string) => void }) {
  const [prefix, setPrefix] = useState("");
  const send = useSend<{ id: string; imported: number }>({ silent: true });
  return (
    <FormDialog
      title="Import models from a custom provider"
      description="Keiko checks the API key against /models, then saves the provider, connects its account, and imports the full list."
      submit="Connect and import"
      onClose={onClose}
      onSubmit={async (f) => {
        const { id, imported } = await send.mutateAsync({
          path: "/provider-nodes",
          body: Object.fromEntries(f),
        });
        toast.success(`Imported ${imported} ${imported === 1 ? "model" : "models"} under ${id}/`);
        onImported?.(id);
      }}
    >
      <SelectField label="API format" name="format" defaultValue="openai">
        <option value="openai">OpenAI-compatible</option>
        <option value="claude">Anthropic (Messages API)</option>
      </SelectField>
      <div className="grid gap-5 sm:grid-cols-2">
        <TextField label="Provider name" name="name" placeholder="Internal LLM" required />
        <TextField label="Model prefix" name="id" placeholder="internal" pattern={"[a-zA-Z0-9_\\-]+"} autoCapitalize="none" spellCheck={false} value={prefix} onChange={(e) => setPrefix(e.target.value)} required hint={<>Call models as <code className="break-all">{prefix.toLowerCase() || "prefix"}/model-id</code>.</>} />
      </div>
      <TextField label="Base URL" name="base_url" type="url" placeholder="https://llm.example.com/v1" required hint="Include the API path, usually /v1. Use HTTPS outside a trusted network." />
      <PasswordField label="API key" name="api_key" autoComplete="off" required hint="Stored encrypted after the model list is fetched." />
    </FormDialog>
  );
}
