import { Mark } from "@/components/mark";
import { BRAND } from "@/lib/brand";

/** Decorative trace: requests that fall back between providers until one answers. */
const traces: [offset: number, width: number, signal: 0 | 1 | 2 | 3][][] = [
  [[4, 34, 1], [38, 46, 2]],
  [[12, 9, 0], [21, 52, 1], [73, 12, 3]],
  [[2, 61, 2]],
  [[27, 6, 0], [33, 5, 0], [38, 41, 1]],
  [[9, 28, 1], [37, 33, 2], [70, 8, 3]],
  [[18, 57, 2], [75, 14, 3]],
  [[6, 11, 0], [17, 66, 1]],
  [[31, 38, 2]],
  [[3, 24, 1], [27, 49, 2], [76, 10, 3]],
];
const fills = ["var(--muted-foreground)", "var(--signal-1)", "var(--signal-2)", "var(--signal-3)"];

export function AuthFrame({ title, intro, children }: { title: string; intro: string; children: React.ReactNode }) {
  return (
    <main className="grid min-h-dvh lg:grid-cols-[minmax(0,28rem)_minmax(0,1fr)]">
      <div className="flex flex-col px-6 py-8 sm:px-10">
        <p className="flex items-center gap-2.5 text-base font-medium">
          <Mark />
          {BRAND}
        </p>
        <div className="my-auto w-full max-w-sm py-12 max-lg:mx-auto">
          <h1 className="text-2xl font-medium text-balance">{title}</h1>
          <p className="mt-2 mb-8 text-pretty text-muted-foreground">{intro}</p>
          {children}
        </div>
      </div>
      <div aria-hidden className="relative hidden overflow-hidden border-s bg-sidebar lg:block">
        <div className="absolute inset-0 flex">
          {Array.from({ length: 8 }, (_, i) => (
            <div key={i} className="flex-1 border-e border-grid" />
          ))}
        </div>
        <div className="absolute inset-0 flex flex-col justify-evenly py-16">
          {traces.map((spans, row) => (
            <div key={row} className="relative h-7">
              {spans.map(([left, width, signal]) => (
                <div
                  key={left}
                  className="absolute inset-y-0 rounded-xs"
                  style={{ insetInlineStart: `${left}%`, width: `${width - 0.4}%`, background: fills[signal], opacity: signal === 0 ? 0.3 : 0.9 }}
                />
              ))}
            </div>
          ))}
        </div>
      </div>
    </main>
  );
}
