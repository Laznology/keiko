"use client";

import { createContext, use } from "react";
import type { Me, Role } from "@/lib/types";

const rank: Record<Role, number> = { viewer: 0, member: 1, admin: 2, owner: 3 };

type Session = { me: Me; gatewayUrl: string | null };

const Context = createContext<Session | null>(null);

export function SessionProvider({ value, children }: { value: Session; children: React.ReactNode }) {
  return <Context value={value}>{children}</Context>;
}

/** Signed-in user. `can` only hides controls; the gateway enforces the role. */
export function useSession() {
  const s = use(Context);
  if (!s) throw new Error("useSession needs SessionProvider");
  return { ...s, can: (min: Role) => rank[s.me.role] >= rank[min] };
}

export const outranks = (a: Role, b: Role) => rank[a] >= rank[b];
