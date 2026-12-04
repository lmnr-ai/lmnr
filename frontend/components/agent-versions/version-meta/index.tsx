import { type AgentVersionItem } from "@/lib/actions/agents";
import { formatRelativeTime } from "@/lib/utils";

import { type VersionSignalRate } from "../use-version-signal-rates";
import HoverList from "./hover-list";
import MetaChip from "./meta-chip";
import SignalChip from "./signal-chip";

/** Commit SHAs shortened to GitHub's 7 characters; other release names as is. */
const releaseNames = (releases: string[]) => releases.map((r) => (/^[0-9a-f]{40}$/i.test(r) ? r.slice(0, 7) : r));

interface VersionMetaProps {
  version: AgentVersionItem;
  signalRate?: VersionSignalRate;
}

/** A version at a glance: age, latest model, release count and signal rate; hovers list the full models and releases. */
export default function VersionMeta({ version, signalRate }: VersionMetaProps) {
  const { models, releases } = version;
  const model = models.at(-1);
  return (
    <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
      <span className="text-xs text-muted-foreground">{formatRelativeTime(version.createdAt)}</span>
      {model && (
        <HoverList title="Models" items={models}>
          <MetaChip>
            <span className="truncate font-mono">{model}</span>
            {models.length > 1 && <span>+{models.length - 1}</span>}
          </MetaChip>
        </HoverList>
      )}
      {releases.length > 0 && (
        <HoverList title="Releases" items={releaseNames(releases)}>
          <MetaChip>
            {releases.length} {releases.length === 1 ? "release" : "releases"}
          </MetaChip>
        </HoverList>
      )}
      {signalRate && <SignalChip rate={signalRate} />}
    </div>
  );
}
