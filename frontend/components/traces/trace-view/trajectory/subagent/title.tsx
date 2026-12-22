import { type GroupRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { plainText } from "@/components/traces/trace-view/trajectory/plain-text";
import RowTitle from "@/components/traces/trace-view/trajectory/step/row-title";
import { useAgentName } from "@/components/traces/trace-view/trajectory/use-agent-name";
import { Skeleton } from "@/components/ui/skeleton";

const Detail = ({ children }: { children: string }) => (
  <span className="min-w-0 truncate text-[13px] text-muted-foreground">{children}</span>
);

/** What a subagent is: the call's description and agent type, else its generated name and the task it was given. */
export default function SubagentTitle({ row }: { row: GroupRow }) {
  const agentName = useAgentName(row);
  const { description, agentType } = row.call?.item ?? {};
  if (description) {
    return (
      <>
        <RowTitle>{plainText(description)}</RowTitle>
        {agentType && <span className="shrink-0 text-[13px] text-muted-foreground">{agentType}</span>}
      </>
    );
  }
  const task = row.call?.item.input ?? row.input;
  if (agentName === null) return <RowTitle>{plainText(task || row.group.name)}</RowTitle>;
  return (
    <>
      {agentName ? <RowTitle className="shrink-0">{agentName}</RowTitle> : <Skeleton className="h-3 w-20 shrink-0" />}
      {task && <Detail>{plainText(task)}</Detail>}
    </>
  );
}
