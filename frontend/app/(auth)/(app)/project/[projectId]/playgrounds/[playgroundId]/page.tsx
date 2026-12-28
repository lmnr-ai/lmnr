import { type Metadata } from "next";
import { notFound } from "next/navigation";

import Playground from "@/components/playground/playground";
import { getPlaygroundConfig } from "@/components/playground/utils";
import { listProjectLlmProfileOptions } from "@/lib/actions/llm-profiles";
import { createPlayground, getPlayground } from "@/lib/actions/playgrounds";
import { getSpan } from "@/lib/actions/span";
import { requireProjectAccess } from "@/lib/authorization";
import { type Playground as PlaygroundType } from "@/lib/playground/types";
import { convertSpanToPlayground } from "@/lib/spans/utils";
import { type Span } from "@/lib/traces/types";

export const metadata: Metadata = {
  title: "Playground",
};

export const dynamic = "force-dynamic";
export const revalidate = 0;

export default async function PlaygroundPage(props: {
  searchParams: Promise<{ spanId?: string }>;
  params: Promise<{ projectId: string; playgroundId: string }>;
}) {
  const params = await props.params;
  await requireProjectAccess(params.projectId);

  if (params.playgroundId === "create") {
    const searchParams = await props.searchParams;
    const spanId = searchParams?.spanId;
    try {
      if (spanId) {
        const span = (await getSpan({
          spanId,
          projectId: params.projectId,
        })) as unknown as Span;

        if (span) {
          const parsedSpanId = spanId.replace(/[0-]+/g, "");

          const [profiles, promptMessages] = await Promise.all([
            listProjectLlmProfileOptions({ projectId: params.projectId }),
            convertSpanToPlayground(span.input),
          ]);
          const config = getPlaygroundConfig(span, profiles);

          const playground = await createPlayground({
            ...config,
            projectId: params.projectId,
            name: `${span.name} - ${parsedSpanId}`,
            promptMessages,
          });

          return <Playground playground={playground as PlaygroundType} />;
        }
      }
      return notFound();
    } catch {
      return notFound();
    }
  }

  const playground = await getPlayground({
    playgroundId: params.playgroundId,
    projectId: params.projectId,
  });

  if (!playground) {
    return notFound();
  }

  return <Playground playground={playground as PlaygroundType} />;
}
