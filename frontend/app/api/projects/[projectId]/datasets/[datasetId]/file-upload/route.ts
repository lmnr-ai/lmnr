import { type NextRequest } from "next/server";
import Papa from "papaparse";

import { assertDatasetInProject } from "@/lib/actions/dataset/assert-in-project";
import { handlerWithAudit } from "@/lib/audit";
import { createDatapoints } from "@/lib/clickhouse/datapoints";
import { generateSequentialUuidsV7 } from "@/lib/utils";

// 25MB file size limit
const MAX_FILE_SIZE = 25 * 1024 * 1024;

export const POST = handlerWithAudit(
  { resource: "datapoint", action: "create" },
  async (
    req: NextRequest,
    props: { params: Promise<{ projectId: string; datasetId: string }> },
    audit
  ): Promise<Response> => {
    const params = await props.params;
    const projectId = params.projectId;
    const datasetId = params.datasetId;
    // Outside the try, which would turn the 404 into a 500.
    await assertDatasetInProject(projectId, datasetId);

    try {
      const formData = await req.formData();
      const file = formData.get("file") as File;

      if (!file) {
        return Response.json({ error: "No file provided" }, { status: 400 });
      }

      // Check file size limit
      if (file.size > MAX_FILE_SIZE) {
        return Response.json(
          { error: `File size exceeds 25MB limit. File size: ${(file.size / 1024 / 1024).toFixed(2)}MB` },
          { status: 413 }
        );
      }

      const filename = file.name;
      const extension = filename.split(".").pop()?.toLowerCase();

      if (!["json", "jsonl", "csv"].includes(extension || "")) {
        return Response.json(
          { error: "Unsupported file format. Supported formats: json, jsonl, csv" },
          { status: 400 }
        );
      }

      // Read file content
      const fileBuffer = await file.arrayBuffer();
      const fileContent = new TextDecoder().decode(fileBuffer);

      let records: any[] = [];

      try {
        if (extension === "json") {
          const parsed = JSON.parse(fileContent);
          records = Array.isArray(parsed) ? parsed : [parsed];
        } else if (extension === "jsonl") {
          records = fileContent
            .split("\n")
            .filter((line) => line.trim())
            .map((line) => JSON.parse(line));
        } else if (extension === "csv") {
          // Use PapaParse for robust CSV parsing
          const parseResult = Papa.parse(fileContent, {
            header: true,
            skipEmptyLines: true,
            transformHeader: (header: string) => header.trim(),
            transform: (value: string) => value.trim(),
          });

          if (parseResult.errors && parseResult.errors.length > 0) {
            const errorMessages = parseResult.errors
              .map((error: any) => `Row ${error.row}: ${error.message}`)
              .join("; ");
            return Response.json({ error: `CSV parsing errors: ${errorMessages}` }, { status: 400 });
          }

          records = parseResult.data;

          // Parse JSON strings in CSV fields
          records = records.map((record: any) => {
            const parsedRecord: any = {};
            for (const [key, value] of Object.entries(record)) {
              if (typeof value === "string" && value.trim()) {
                try {
                  parsedRecord[key] = JSON.parse(value);
                } catch {
                  // If parsing fails, keep as string
                  parsedRecord[key] = value;
                }
              } else {
                parsedRecord[key] = value;
              }
            }
            return parsedRecord;
          });
        }
      } catch (parseError) {
        return Response.json(
          {
            error: `Failed to parse ${extension} file: ${parseError instanceof Error ? parseError.message : "Unknown error"}`,
          },
          { status: 400 }
        );
      }

      if (records.length === 0) {
        return Response.json({ error: "No valid records found in file" }, { status: 400 });
      }

      const ids = generateSequentialUuidsV7(records.length);

      // Prepare datapoints for ClickHouse
      const datapointsWithIds = records.map((record, index) => {
        // Extract data, target, and metadata from the record
        // If record has these specific keys, use them; otherwise put everything in data
        const { data, target, metadata, ...rest } = record;

        return {
          id: ids[index],
          data: data !== undefined ? data : Object.keys(rest).length > 0 ? rest : record,
          target: target || {},
          metadata: metadata || {},
          createdAt: new Date().toISOString(),
        };
      });

      // Insert into ClickHouse
      await createDatapoints(projectId, datasetId, datapointsWithIds);
      await audit.target(ids, { parent: { datasetId } });

      return Response.json({
        success: true,
        message: `Successfully uploaded ${records.length} datapoints`,
        count: records.length,
      });
    } catch (error) {
      console.error("Error uploading file:", error);
      return Response.json(
        { error: error instanceof Error ? error.message : "Internal server error" },
        { status: 500 }
      );
    }
  }
);
