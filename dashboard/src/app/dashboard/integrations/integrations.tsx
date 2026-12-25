"use client";

import { useSyncExternalStore } from "react";
import { Code, CopyButton, PageHeader } from "@/components/data";
import { useSession } from "@/components/session";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

const KEY = "sk-9r-YOUR_KEY";
const MODEL = "anthropic/claude-sonnet-4-6";

const snippets = (url: string): Record<string, { name: string; note?: string; code: string }> => ({
  curl: {
    name: "curl",
    code: `curl ${url}/v1/chat/completions \\
  -H "Authorization: Bearer ${KEY}" \\
  -H "Content-Type: application/json" \\
  -d '{"model": "${MODEL}", "messages": [{"role": "user", "content": "Hello"}]}'`,
  },
  openai: {
    name: "OpenAI SDK",
    code: `from openai import OpenAI

client = OpenAI(base_url="${url}/v1", api_key="${KEY}")
reply = client.chat.completions.create(
    model="${MODEL}",
    messages=[{"role": "user", "content": "Hello"}],
)
print(reply.choices[0].message.content)`,
  },
  anthropic: {
    name: "Anthropic SDK",
    code: `from anthropic import Anthropic

client = Anthropic(base_url="${url}", api_key="${KEY}")
reply = client.messages.create(
    model="${MODEL}",
    max_tokens=512,
    messages=[{"role": "user", "content": "Hello"}],
)
print(reply.content[0].text)`,
  },
  gemini: {
    name: "Google GenAI",
    code: `from google import genai

client = genai.Client(api_key="${KEY}", http_options={"base_url": "${url}"})
reply = client.models.generate_content(model="${MODEL}", contents="Hello")
print(reply.text)`,
  },
  claude: {
    name: "Claude Code",
    code: `export ANTHROPIC_BASE_URL="${url}"
export ANTHROPIC_API_KEY="${KEY}"
claude --model ${MODEL}`,
  },
  codex: {
    name: "Codex",
    note: "Add this to ~/.codex/config.toml, then set GATEWAY_API_KEY to your virtual key.",
    code: `model = "openai/gpt-4o"
model_provider = "gateway"

[model_providers.gateway]
name = "Gateway"
base_url = "${url}/v1"
env_key = "GATEWAY_API_KEY"
wire_api = "responses"`,
  },
  mcp: {
    name: "MCP",
    note: "Works in any client that accepts an HTTP MCP server.",
    code: `{
  "mcpServers": {
    "gateway": {
      "type": "http",
      "url": "${url}/mcp",
      "headers": { "Authorization": "Bearer ${KEY}" }
    }
  }
}`,
  },
});

/** Without PUBLIC_GATEWAY_URL, assumes the gateway's default port on this host. */
const guess = () => `${location.protocol}//${location.hostname}:20128`;

export function Integrations() {
  const { gatewayUrl } = useSession();
  const guessed = useSyncExternalStore(() => () => {}, guess, () => "http://localhost:20128");
  const url = (gatewayUrl ?? guessed).replace(/\/+$/, "");
  return (
    <>
      <PageHeader title="Integrations" intro="Point an existing client at the gateway. Only the base URL and the key change." />
      <div className="mb-6 flex flex-wrap items-center gap-3">
        <p className="min-w-0 rounded-md border bg-card px-3 py-1.5 font-mono text-xs leading-5 break-all">{url}</p>
        <CopyButton text={url} label="Copy URL" />
      </div>
      <Tabs defaultValue="curl" className="max-w-4xl gap-4">
        <div className="overflow-x-auto">
          <TabsList>
            {Object.entries(snippets(url)).map(([k, s]) => (
              <TabsTrigger key={k} value={k}>
                {s.name}
              </TabsTrigger>
            ))}
          </TabsList>
        </div>
        {Object.entries(snippets(url)).map(([k, s]) => (
          <TabsContent key={k} value={k} className="grid min-w-0 gap-3">
            {s.note && <p className="text-pretty text-muted-foreground">{s.note}</p>}
            <Code text={s.code} className="bg-card" />
            <div>
              <CopyButton text={s.code} />
            </div>
          </TabsContent>
        ))}
      </Tabs>
    </>
  );
}
