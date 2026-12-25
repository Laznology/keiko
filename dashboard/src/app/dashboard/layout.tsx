import { SessionProvider } from "@/components/session";
import { Shell } from "@/components/shell";
import { DEFAULT_SIGNALS } from "@/lib/brand";
import { gateway, requireMe } from "@/lib/server";
import type { Settings } from "@/lib/types";

export default async function DashboardLayout({ children }: { children: React.ReactNode }) {
  const { me, token } = await requireMe();
  const res = await gateway("/settings", { token });
  const saved = res.ok ? ((await res.json()) as Settings).theme_signals : DEFAULT_SIGNALS;
  const signals = saved.map((c, i) => (/^#[0-9a-f]{6}$/i.test(c) ? c : DEFAULT_SIGNALS[i]));
  return (
    <SessionProvider value={{ me, gatewayUrl: process.env.PUBLIC_GATEWAY_URL || null }}>
      <style>{`:root{${signals.map((c, i) => `--signal-${i + 1}-src:${c}`).join(";")}}`}</style>
      <Shell>{children}</Shell>
    </SessionProvider>
  );
}
