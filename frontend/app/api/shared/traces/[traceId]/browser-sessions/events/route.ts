import { getSharedBrowserSessionEvents } from "@/lib/actions/shared/browser-session-events";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ traceId: string }>(async (_req, { params }) => {
  const { traceId } = await params;
  const res = await getSharedBrowserSessionEvents({ traceId });

  const stream = new ReadableStream({
    async start(controller) {
      controller.enqueue("["); // Start JSON array

      let isFirst = true;
      const resultStream = res.stream();

      try {
        for await (const row of resultStream) {
          if (!isFirst) {
            controller.enqueue(",");
          }
          controller.enqueue(JSON.stringify(row));
          isFirst = false;
        }

        controller.enqueue("]"); // End JSON array
        controller.close();
      } catch (error) {
        controller.error(error);
      }
    },
  });

  return new Response(stream, {
    headers: {
      "Content-Type": "application/json",
    },
  });
});
