import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

import { columns } from "./columns";

// The server refuses audit events to members, so this draws the table's columns without fetching.
export default function AuditLogRestrictedTable() {
  return (
    <div className="overflow-x-auto rounded-md border bg-surface-up">
      <Table>
        <TableHeader>
          <TableRow>
            {columns.map((c) => (
              <TableHead key={c.id} className="px-3 whitespace-nowrap">
                {typeof c.header === "string" ? c.header : null}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          <TableRow>
            <TableCell colSpan={columns.length} className="p-8 text-center">
              <p className="text-sm text-muted-foreground">Only workspace owners and admins can see the audit log.</p>
            </TableCell>
          </TableRow>
        </TableBody>
      </Table>
    </div>
  );
}
