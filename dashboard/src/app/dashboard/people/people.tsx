"use client";

import { Plus, X } from "lucide-react";
import { useState } from "react";
import { type Column, Empty, LoadError, Loading, PageHeader, QueryTable, RowMenu, State, Tag, Time } from "@/components/data";
import { FormDialog, SelectField, SelectInput, TextField } from "@/components/form";
import { SecretDialog } from "@/components/secret-dialog";
import { outranks, useSession } from "@/components/session";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useConfirm } from "@/components/use-confirm";
import { useGet, useSend } from "@/lib/api";
import { day } from "@/lib/format";
import type { Project, Role, Team, TeamMember, User } from "@/lib/types";

const roles: [Role, string][] = [["viewer", "Viewer"], ["member", "Member"], ["admin", "Admin"], ["owner", "Owner"]];
const roleHelp = "Viewers read their own data. Members also create their own keys. Admins manage everything except owners.";

export function People() {
  return (
    <>
      <PageHeader title="People" intro="Who can sign in, and the teams and projects that keys and budgets belong to." />
      <Tabs defaultValue="users" className="gap-4">
        <TabsList>
          <TabsTrigger value="users">Users</TabsTrigger>
          <TabsTrigger value="teams">Teams</TabsTrigger>
          <TabsTrigger value="projects">Projects</TabsTrigger>
        </TabsList>
        <TabsContent value="users">
          <Users />
        </TabsContent>
        <TabsContent value="teams">
          <Teams />
        </TabsContent>
        <TabsContent value="projects">
          <Projects />
        </TabsContent>
      </Tabs>
    </>
  );
}

function Users() {
  const { me, can } = useSession();
  const admin = can("admin");
  const users = useGet<User[]>("/users");
  const [open, setOpen] = useState<User | "new">();
  const [secret, setSecret] = useState<{ email: string; password: string }>();
  const [confirmation, ask] = useConfirm();
  const send = useSend();
  const run = useSend<{ temporary_password: string }>({ silent: true });

  const columns: Column<User>[] = [
    {
      head: "User",
      className: "min-w-48",
      cell: (u) => (
        <>
          <span className="font-medium break-all">{u.name || u.email}</span>
          {u.id === me.id && <Tag className="ms-2">You</Tag>}
          {u.name && <span className="block text-xs break-all text-muted-foreground">{u.email}</span>}
        </>
      ),
    },
    { head: "Role", cell: (u) => <span className="capitalize">{u.role}</span> },
    { head: "State", cell: (u) => (u.status === "disabled" ? <State tone="off">Disabled</State> : u.locked_until ? <State tone="warn">Locked out</State> : <State>Active</State>) },
    { head: "Signs in with", cell: (u) => (u.auth_provider === "oidc" ? "Single sign-on" : "Password") },
    { head: "Last sign-in", cell: (u) => <Time iso={u.last_login_at} /> },
    ...(admin
      ? [
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (u: User) =>
              outranks(me.role, u.role) && (
                <RowMenu label={`Actions for ${u.email}`}>
                  <DropdownMenuItem onSelect={() => setOpen(u)}>Edit</DropdownMenuItem>
                  {u.locked_until && <DropdownMenuItem onSelect={() => send.mutate({ path: `/users/${u.id}/unlock`, done: "User unlocked" })}>Unlock sign-in</DropdownMenuItem>}
                  {u.id !== me.id && (
                    <>
                      <DropdownMenuItem
                        onSelect={() =>
                          ask({
                            title: `Reset password for ${u.email}?`,
                            body: "Their current password stops working. You get a temporary one to pass on, and they choose a new one when they sign in.",
                            action: "Reset password",
                            run: async () => setSecret({ email: u.email, password: (await run.mutateAsync({ path: `/users/${u.id}/reset-password` })).temporary_password }),
                          })
                        }
                      >
                        Reset password
                      </DropdownMenuItem>
                      {u.status === "active" ? (
                        <DropdownMenuItem onSelect={() => ask({ title: `Disable ${u.email}?`, body: "They are signed out right away. Their virtual keys keep working until you revoke them.", action: "Disable user", run: () => run.mutateAsync({ method: "PATCH", path: `/users/${u.id}`, body: { status: "disabled" }, done: "User disabled" }) })}>
                          Disable
                        </DropdownMenuItem>
                      ) : (
                        <DropdownMenuItem onSelect={() => send.mutate({ method: "PATCH", path: `/users/${u.id}`, body: { status: "active" }, done: "User enabled" })}>Enable</DropdownMenuItem>
                      )}
                      <DropdownMenuSeparator />
                      <DropdownMenuItem variant="destructive" onSelect={() => ask({ title: `Remove ${u.email}?`, body: "They lose access and leave every team. Their virtual keys stay, without an owner.", action: "Remove user", run: () => run.mutateAsync({ method: "DELETE", path: `/users/${u.id}`, done: "User removed" }) })}>
                        Remove
                      </DropdownMenuItem>
                    </>
                  )}
                </RowMenu>
              ),
          },
        ]
      : []),
  ];

  return (
    <div className="grid gap-4">
      {admin && (
        <Button className="justify-self-start" onClick={() => setOpen("new")}>
          <Plus />
          Add user
        </Button>
      )}
      <QueryTable label="Users" query={users} rows={users.data} columns={columns} rowKey={(u) => u.id} empty={<Empty title="No users" />} />
      {open && <UserDialog current={open === "new" ? undefined : open} onClose={() => setOpen(undefined)} onCreated={setSecret} />}
      {secret && <SecretDialog title="Pass on this temporary password" body={`For ${secret.email}. It is shown only once, and has to be changed at the next sign-in.`} secret={secret.password} onClose={() => setSecret(undefined)} />}
      {confirmation}
    </div>
  );
}

function UserDialog({ current: u, onClose, onCreated }: { current?: User; onClose: () => void; onCreated: (s: { email: string; password: string }) => void }) {
  const { me } = useSession();
  const send = useSend<{ temporary_password?: string }>({ silent: true });
  return (
    <FormDialog
      title={u ? `Edit ${u.email}` : "Add user"}
      description={u ? undefined : "You get a temporary password to pass on."}
      submit={u ? "Save" : "Add user"}
      onClose={onClose}
      onSubmit={async (f) => {
        if (u) return send.mutateAsync({ method: "PATCH", path: `/users/${u.id}`, body: { name: f.get("name"), role: f.get("role") }, done: "User saved" });
        const email = String(f.get("email"));
        const r = await send.mutateAsync({ path: "/users", body: { email, name: f.get("name"), role: f.get("role") } });
        if (r.temporary_password) onCreated({ email, password: r.temporary_password });
      }}
    >
      {!u && <TextField label="Email" name="email" type="email" autoComplete="off" required />}
      <TextField label="Name" name="name" defaultValue={u?.name} autoComplete="off" />
      <SelectField label="Role" name="role" defaultValue={u?.role ?? "member"} hint={roleHelp}>
        {roles
          .filter(([r]) => outranks(me.role, r))
          .map(([r, t]) => (
            <option key={r} value={r}>
              {t}
            </option>
          ))}
      </SelectField>
    </FormDialog>
  );
}

function Teams() {
  const { can } = useSession();
  const admin = can("admin");
  const teams = useGet<Team[]>("/teams");
  const [open, setOpen] = useState<Team | "new">();
  const [members, setMembers] = useState<Team>();
  const [confirmation, ask] = useConfirm();
  const run = useSend({ silent: true });
  const columns: Column<Team>[] = [
    {
      head: "Team",
      className: "min-w-48",
      cell: (t) => (
        <>
          <span className="font-medium">{t.name}</span>
          {t.description && <span className="block text-xs text-muted-foreground">{t.description}</span>}
        </>
      ),
    },
    {
      head: "Members",
      cell: (t) => (
        <Button variant="outline" size="sm" aria-label={`Members of ${t.name}`} onClick={() => setMembers(t)}>
          {t.member_count} {t.member_count === 1 ? "member" : "members"}
        </Button>
      ),
    },
    { head: "Created", cell: (t) => day(t.created_at) },
    ...(admin
      ? [
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (t: Team) => (
              <RowMenu label={`Actions for ${t.name}`}>
                <DropdownMenuItem onSelect={() => setOpen(t)}>Edit</DropdownMenuItem>
                <DropdownMenuItem variant="destructive" onSelect={() => ask({ title: `Delete ${t.name}?`, body: "Its keys and projects stay, without a team. Its members keep their accounts.", action: "Delete team", run: () => run.mutateAsync({ method: "DELETE", path: `/teams/${t.id}`, done: "Team deleted" }) })}>
                  Delete
                </DropdownMenuItem>
              </RowMenu>
            ),
          },
        ]
      : []),
  ];
  const current = open === "new" ? undefined : open;
  return (
    <div className="grid gap-4">
      {admin && (
        <Button className="justify-self-start" onClick={() => setOpen("new")}>
          <Plus />
          New team
        </Button>
      )}
      <QueryTable label="Teams" query={teams} rows={teams.data} columns={columns} rowKey={(t) => t.id} empty={<Empty title="No teams">Group users to track usage and set budgets together.</Empty>} />
      {open && (
        <FormDialog
          title={current ? `Edit ${current.name}` : "New team"}
          submit={current ? "Save" : "Create team"}
          onClose={() => setOpen(undefined)}
          onSubmit={(f) => run.mutateAsync({ method: current ? "PATCH" : "POST", path: current ? `/teams/${current.id}` : "/teams", body: { name: f.get("name"), description: f.get("description") }, done: current ? "Team saved" : "Team created" })}
        >
          <TextField label="Name" name="name" defaultValue={current?.name} required />
          <TextField label="Description" name="description" defaultValue={current?.description} />
        </FormDialog>
      )}
      {members && <Members team={members} admin={admin} onClose={() => setMembers(undefined)} />}
      {confirmation}
    </div>
  );
}

function Members({ team, admin, onClose }: { team: Team; admin: boolean; onClose: () => void }) {
  const members = useGet<TeamMember[]>(`/teams/${team.id}/members`);
  const users = useGet<User[]>("/users", { enabled: admin });
  const send = useSend();
  const others = users.data?.filter((u) => !members.data?.some((m) => m.user_id === u.id)) ?? [];
  const put = (user_id: string, role: string) => send.mutate({ path: `/teams/${team.id}/members`, body: { user_id, role } });
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{team.name}</DialogTitle>
          <DialogDescription>Changes are saved right away.</DialogDescription>
        </DialogHeader>
        {members.error ? (
          <LoadError error={members.error} retry={members.refetch} />
        ) : !members.data ? (
          <Loading rows={3} />
        ) : (
          <ul className="divide-y">
            {members.data.length === 0 && <li className="py-3 text-muted-foreground">No members yet.</li>}
            {members.data.map((m) => (
              <li key={m.user_id} className="flex items-center gap-3 py-2">
                <span className="min-w-0 flex-1 break-all">{m.email}</span>
                {admin ? (
                  <>
                    <SelectInput aria-label={`Role of ${m.email}`} value={m.role} onChange={(e) => put(m.user_id, e.target.value)} className="w-28 shrink-0">
                      <option value="member">Member</option>
                      <option value="lead">Lead</option>
                    </SelectInput>
                    <Button variant="ghost" size="icon" aria-label={`Remove ${m.email} from the team`} onClick={() => send.mutate({ method: "DELETE", path: `/teams/${team.id}/members/${m.user_id}` })}>
                      <X />
                    </Button>
                  </>
                ) : (
                  <span className="text-muted-foreground capitalize">{m.role}</span>
                )}
              </li>
            ))}
          </ul>
        )}
        {admin && others.length > 0 && (
          <SelectInput aria-label="Add a member" value="" onChange={(e) => put(e.target.value, "member")}>
            <option value="" disabled>
              Add a member
            </option>
            {others.map((u) => (
              <option key={u.id} value={u.id}>
                {u.email}
              </option>
            ))}
          </SelectInput>
        )}
      </DialogContent>
    </Dialog>
  );
}

function Projects() {
  const { can } = useSession();
  const admin = can("admin");
  const projects = useGet<Project[]>("/projects");
  const teams = useGet<Team[]>("/teams");
  const [open, setOpen] = useState(false);
  const [confirmation, ask] = useConfirm();
  const run = useSend({ silent: true });
  const columns: Column<Project>[] = [
    {
      head: "Project",
      className: "min-w-48",
      cell: (p) => (
        <>
          <span className="font-medium">{p.name}</span>
          {p.description && <span className="block text-xs text-muted-foreground">{p.description}</span>}
        </>
      ),
    },
    { head: "Team", cell: (p) => teams.data?.find((t) => t.id === p.team_id)?.name ?? <span className="text-muted-foreground">None</span> },
    { head: "Created", cell: (p) => day(p.created_at) },
    ...(admin
      ? [
          {
            head: <span className="sr-only">Actions</span>,
            end: true,
            cell: (p: Project) => (
              <RowMenu label={`Actions for ${p.name}`}>
                <DropdownMenuItem variant="destructive" onSelect={() => ask({ title: `Delete ${p.name}?`, body: "Its keys keep working, without a project.", action: "Delete project", run: () => run.mutateAsync({ method: "DELETE", path: `/projects/${p.id}`, done: "Project deleted" }) })}>
                  Delete
                </DropdownMenuItem>
              </RowMenu>
            ),
          },
        ]
      : []),
  ];
  return (
    <div className="grid gap-4">
      {admin && (
        <Button className="justify-self-start" onClick={() => setOpen(true)}>
          <Plus />
          New project
        </Button>
      )}
      <QueryTable label="Projects" query={projects} rows={projects.data} columns={columns} rowKey={(p) => p.id} empty={<Empty title="No projects">Use projects to separate spend within a team.</Empty>} />
      {open && (
        <FormDialog title="New project" submit="Create project" onClose={() => setOpen(false)} onSubmit={(f) => run.mutateAsync({ path: "/projects", body: { name: f.get("name"), description: f.get("description"), team_id: f.get("team_id") || null }, done: "Project created" })}>
          <TextField label="Name" name="name" required />
          <TextField label="Description" name="description" />
          <SelectField label="Team" name="team_id" defaultValue="">
            <option value="">No team</option>
            {teams.data?.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </SelectField>
        </FormDialog>
      )}
      {confirmation}
    </div>
  );
}
