"use client";

import { cn } from "cn";
import { Blocks, BookOpen, Boxes, Calculator, ChartNoAxesGantt, ChevronsUpDown, FlaskConical, Gauge, KeyRound, List, LogOut, Menu, Moon, Plug, Route, ScrollText, Settings2, Sun, TerminalSquare, TriangleAlert, Users, WalletCards } from "lucide-react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useState } from "react";
import { Mark } from "@/components/mark";
import { useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { request } from "@/lib/api";
import { BRAND } from "@/lib/brand";
import type { Role } from "@/lib/types";

type Item = { href: string; label: string; icon: typeof Menu; min?: Role };

const groups: { label: string; items: Item[] }[] = [
  {
    label: "Observe",
    items: [
      { href: "/dashboard", label: "Overview", icon: ChartNoAxesGantt },
      { href: "/dashboard/requests", label: "Requests", icon: List },
      { href: "/dashboard/quota", label: "Account limits", icon: Gauge },
      { href: "/dashboard/audit", label: "Audit log", icon: ScrollText, min: "admin" },
    ],
  },
  {
    label: "Route",
    items: [
      { href: "/dashboard/providers", label: "Providers", icon: Plug },
      { href: "/dashboard/models", label: "Models", icon: Boxes },
      { href: "/dashboard/routing", label: "Routing", icon: Route },
      { href: "/dashboard/mcp", label: "MCP gateway", icon: Blocks },
      { href: "/dashboard/playground", label: "Playground", icon: FlaskConical, min: "member" },
    ],
  },
  {
    label: "Control",
    items: [
      { href: "/dashboard/keys", label: "Virtual keys", icon: KeyRound },
      { href: "/dashboard/budgets", label: "Budgets", icon: WalletCards },
      { href: "/dashboard/people", label: "People", icon: Users },
    ],
  },
  {
    label: "Set up",
    items: [
      { href: "/dashboard/integrations", label: "Integrations", icon: TerminalSquare },
      { href: "/dashboard/docs", label: "API docs", icon: BookOpen },
      { href: "/dashboard/tokens", label: "Token calculator", icon: Calculator },
      { href: "/dashboard/settings", label: "Settings", icon: Settings2 },
    ],
  },
];

function Nav({ onNavigate }: { onNavigate?: () => void }) {
  const path = usePathname();
  const { can } = useSession();
  return (
    <nav aria-label="Main" className="grid content-start gap-5 overflow-y-auto px-3 pt-1 pb-4">
      {groups.map((g) => (
        <div key={g.label}>
          <p className="px-2 pb-1.5 text-xs text-muted-foreground">{g.label}</p>
          <ul className="grid gap-0.5">
            {g.items
              .filter((i) => !i.min || can(i.min))
              .map(({ href, label, icon: Icon }) => {
                const active = href === "/dashboard" ? path === href : path.startsWith(href);
                return (
                  <li key={href}>
                    <Link
                      href={href}
                      onClick={onNavigate}
                      aria-current={active ? "page" : undefined}
                      className={cn(
                        "flex h-8 items-center gap-2.5 rounded-md px-2 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
                        active ? "bg-accent font-medium" : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
                      )}
                    >
                      <Icon aria-hidden className="size-4 shrink-0" strokeWidth={1.5} />
                      {label}
                    </Link>
                  </li>
                );
              })}
          </ul>
        </div>
      ))}
    </nav>
  );
}

function toggleTheme() {
  const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
  document.documentElement.dataset.theme = next;
  document.cookie = `theme=${next}; path=/; max-age=31536000; samesite=lax`;
}

function UserMenu() {
  const { me } = useSession();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-start outline-none hover:bg-accent/60 focus-visible:ring-[3px] focus-visible:ring-ring/50">
        <span className="min-w-0 flex-1">
          <span className="block truncate font-medium">{me.name || me.email}</span>
          <span className="block truncate text-xs text-muted-foreground capitalize">{me.role}</span>
        </span>
        <ChevronsUpDown aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-56">
        <DropdownMenuLabel className="truncate font-normal text-muted-foreground">{me.email}</DropdownMenuLabel>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={toggleTheme}>
          <Sun className="hidden in-data-[theme=dark]:block" />
          <Moon className="in-data-[theme=dark]:hidden" />
          <span className="hidden in-data-[theme=dark]:inline">Light theme</span>
          <span className="in-data-[theme=dark]:hidden">Dark theme</span>
        </DropdownMenuItem>
        {me.auth_provider === "password" && (
          <DropdownMenuItem asChild>
            <Link href="/change-password">
              <KeyRound />
              Change password
            </Link>
          </DropdownMenuItem>
        )}
        <DropdownMenuItem onSelect={() => request("/api/auth/logout", { method: "POST" }).then(() => location.assign("/login"))}>
          <LogOut />
          Sign out
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function Brand() {
  return (
    <Link href="/dashboard" className="flex h-14 items-center gap-2.5 px-5 text-base font-medium outline-none focus-visible:underline">
      <Mark />
      {BRAND}
    </Link>
  );
}

export function Shell({ children }: { children: React.ReactNode }) {
  const { me } = useSession();
  const [open, setOpen] = useState(false);
  return (
    <div className="min-h-dvh lg:grid lg:grid-cols-[15rem_minmax(0,1fr)]">
      <a href="#main" className="sr-only z-50 rounded-md bg-primary px-3 py-2 text-primary-foreground focus:not-sr-only focus:fixed focus:start-3 focus:top-3">
        Skip to content
      </a>
      <aside className="sticky top-0 hidden h-dvh grid-rows-[auto_minmax(0,1fr)_auto] border-e bg-sidebar lg:grid">
        <Brand />
        <Nav />
        <div className="border-t p-3">
          <UserMenu />
        </div>
      </aside>
      <header className="sticky top-0 z-30 flex items-center justify-between border-b bg-sidebar pe-3 lg:hidden">
        <Brand />
        <Sheet open={open} onOpenChange={setOpen}>
          <SheetTrigger asChild>
            <Button variant="ghost" size="icon" aria-label="Open menu">
              <Menu />
            </Button>
          </SheetTrigger>
          <SheetContent side="left" aria-describedby={undefined} className="grid w-72 grid-rows-[auto_minmax(0,1fr)_auto] gap-0 bg-sidebar">
            <SheetTitle className="flex h-14 items-center gap-2.5 px-5 text-base font-medium">
              <Mark />
              {BRAND}
            </SheetTitle>
            <Nav onNavigate={() => setOpen(false)} />
            <div className="border-t p-3">
              <UserMenu />
            </div>
          </SheetContent>
        </Sheet>
      </header>
      <main id="main" className="min-w-0">
        {me.insecure_defaults.length > 0 && (
          <p className="flex items-start gap-2.5 border-b bg-card px-4 py-2.5 sm:px-6">
            <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-warning" />
            <span className="min-w-0">
              The gateway is running with default secrets. Set <span className="font-mono text-xs break-words">{me.insecure_defaults.join(", ")}</span> before production.
            </span>
          </p>
        )}
        <div className="mx-auto max-w-[96rem] px-4 py-6 sm:px-6 lg:px-8 lg:py-8">{children}</div>
      </main>
    </div>
  );
}
