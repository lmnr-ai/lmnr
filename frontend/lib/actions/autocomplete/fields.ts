export const AUTOCOMPLETE_FIELDS: Record<string, string[]> = {
  traces: ["top_span_name", "tags", "span_names", "clusters"],
  spans: ["name", "tags", "model"],
  sessions: ["clusters"],
};

export const FIELD_TO_CACHE_KEY: Record<string, Record<string, string>> = {
  traces: {
    top_span_name: "top_span_names",
    tags: "tags",
    span_names: "names",
  },
  spans: {
    name: "names",
    tags: "tags",
    model: "models",
  },
};
