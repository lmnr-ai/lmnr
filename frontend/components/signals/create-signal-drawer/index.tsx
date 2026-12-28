"use client";

import { useParams } from "next/navigation";
import { type PropsWithChildren, useCallback, useEffect } from "react";
import { FormProvider, useForm } from "react-hook-form";

import { Sheet, SheetContent, SheetTrigger } from "@/components/ui/sheet";

import ManageSignalContent from "./manage-signal-content";
import { getDefaultValues, type ManageSignalForm } from "./types";

export { default as ManageSignalPanel } from "./manage-signal-panel";
export { type ManageSignalForm } from "./types";

export default function CreateSignalDrawer({
  children,
  open,
  setOpen,
  defaultValues: initialValues,
  onSuccess,
}: PropsWithChildren<{
  open: boolean;
  setOpen: (open: boolean) => void;
  defaultValues?: ManageSignalForm;
  onSuccess?: (signal: ManageSignalForm) => Promise<void>;
}>) {
  const { projectId } = useParams();

  const convertToFormValues = useCallback(
    (values: ManageSignalForm | undefined): ManageSignalForm => {
      if (!values) return getDefaultValues(String(projectId));
      return values;
    },
    [projectId]
  );

  const form = useForm<ManageSignalForm>({
    defaultValues: convertToFormValues(initialValues),
    mode: "onChange",
  });

  useEffect(() => {
    if (open) {
      form.reset(convertToFormValues(initialValues));
    }
  }, [open, form, initialValues, convertToFormValues]);

  const onOpenChange = useCallback(
    (nextOpen: boolean) => {
      setOpen(nextOpen);
      if (!nextOpen) {
        form.reset(getDefaultValues(String(projectId)));
      }
    },
    [form, projectId, setOpen]
  );

  const onClose = useCallback(() => onOpenChange(false), [onOpenChange]);

  const onSubmitComplete = useCallback(
    (_data: ManageSignalForm) => {
      setOpen(false);
      form.reset(getDefaultValues(String(projectId)));
    },
    [form, projectId, setOpen]
  );

  return (
    <FormProvider {...form}>
      <Sheet open={open} onOpenChange={onOpenChange}>
        {children && <SheetTrigger asChild>{children}</SheetTrigger>}
        <SheetContent side="right" className="sm:max-w-none! p-0 flex flex-col w-[45vw]">
          <ManageSignalContent
            variant="sheet"
            onClose={onClose}
            onSuccess={onSuccess}
            onSubmitComplete={onSubmitComplete}
          />
        </SheetContent>
      </Sheet>
    </FormProvider>
  );
}
