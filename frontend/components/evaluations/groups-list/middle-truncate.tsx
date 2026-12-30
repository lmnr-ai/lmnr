import { cn } from "@/lib/utils";

const TAIL = 10;

// CSS can only ellipsize at the end, so the tail is pinned and only the head shrinks. The split
// halves are flex items, which screen readers announce apart, so they read the whole text instead.
export default function MiddleTruncate({ text, className }: { text: string; className?: string }) {
  if (text.length <= TAIL) return <span className={cn("min-w-0 truncate", className)}>{text}</span>;
  return (
    <span className={cn("flex min-w-0", className)}>
      <span className="sr-only">{text}</span>
      <span aria-hidden className="overflow-hidden text-ellipsis whitespace-pre">
        {text.slice(0, -TAIL)}
      </span>
      <span aria-hidden className="shrink-0 whitespace-pre">
        {text.slice(-TAIL)}
      </span>
    </span>
  );
}
