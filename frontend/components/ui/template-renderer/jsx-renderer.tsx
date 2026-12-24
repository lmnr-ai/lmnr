import { Eye } from "lucide-react";
import { useEffect, useRef } from "react";

import { useResolvedTheme } from "@/components/theme/theme-provider";
import { type AppTheme } from "@/lib/app-theme";
import { cn } from "@/lib/utils";

import { normalizeTemplateCode } from "./normalize";
import { LAMINAR_IFRAME_THEME, laminarIframeThemeCss, laminarIframeThemeJson, tokenCss } from "./theme";

const MESSAGE_TYPE = "__TEMPLATE_DATA_UPDATE__";
const SELECT_SPAN_MESSAGE_TYPE = "__TEMPLATE_SELECT_SPAN__";
const THEME_MESSAGE_TYPE = "__TEMPLATE_THEME__";
const HEIGHT_MESSAGE_TYPE = "__TEMPLATE_HEIGHT__";

// Template code is untrusted, so the frame is sandboxed WITHOUT `allow-same-origin`:
// it gets an opaque origin and cannot reach the app's DOM, cookies, or APIs.
// An opaque origin can only be addressed as "*"; both sides check `event.source`
// instead of `event.origin`.
const FRAME_TARGET_ORIGIN = "*";

const createIframeContent = (templateCode: string, theme: AppTheme, parentOrigin: string): string => {
  const escapedTemplateCode = templateCode
    .replace(/\\/g, "\\\\")
    .replace(/`/g, "\\`")
    .replace(/\$/g, "\\$")
    .replace(/<\/script/gi, "<\\/script");

  const themeJson = laminarIframeThemeJson();
  const bodyFontFamily = LAMINAR_IFRAME_THEME.fontFamily.sans.map((f) => (f.includes(" ") ? `'${f}'` : f)).join(", ");

  return `<!DOCTYPE html>
<html lang="en" data-theme="${theme}">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta http-equiv="Content-Security-Policy" content="default-src 'self' 'unsafe-inline' 'unsafe-eval' https://esm.sh https://cdn.jsdelivr.net; script-src 'self' 'unsafe-inline' 'unsafe-eval' https://esm.sh https://cdn.jsdelivr.net; style-src 'self' 'unsafe-inline'; connect-src https://esm.sh https://cdn.jsdelivr.net; img-src data: blob:;">

  <script>
    (function blockNetworkApis() {
      const blocked = () => { throw new Error('Network requests are disabled inside template renderers.'); };
      try { window.fetch = blocked; } catch {}
      try { window.XMLHttpRequest = function() { blocked(); }; } catch {}
      try { window.WebSocket = function() { blocked(); }; } catch {}
      try { window.EventSource = function() { blocked(); }; } catch {}
      try {
        if (navigator && typeof navigator.sendBeacon === 'function') {
          navigator.sendBeacon = () => { blocked(); };
        }
      } catch {}
    })();
  </script>

  
  <style>
    ${laminarIframeThemeCss()}
    * { box-sizing: border-box; }
    html, body { min-height: 100%; }
    #root { min-height: 100%; }
    body { 
      margin: 0; 
      font-family: ${bodyFontFamily};
      line-height: 1.5;
      background: ${tokenCss("background")};
      color: ${tokenCss("foreground")};
      overflow-x: hidden;
      overflow-y: auto;
    }
    *::-webkit-scrollbar { width: 6px; height: 1px; }
    *::-webkit-scrollbar-track { background: ${tokenCss("secondary")}; }
    *::-webkit-scrollbar-thumb { background: ${tokenCss("border")}; border-radius: 10px; }
    *::-webkit-scrollbar-thumb:hover { background: ${tokenCss("border", 0.8)}; }
    html, body { scrollbar-color: ${tokenCss("border")} ${tokenCss("border", 0.2)}; }
    .error { color: ${tokenCss("destructive-text")}; padding: 1rem; font-size: 0.875rem; }
    .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
  </style>
</head>
<body>
  <div id="root" />
  
  <script type="module">
    const PARENT_ORIGIN = ${JSON.stringify(parentOrigin)};
    const LAMINAR_THEME = ${themeJson};

    const DEPENDENCY_TIMEOUT_MS = 10000;
    const DEPENDENCY_SOURCES = [
      {
        name: 'esm.sh',
        urls: {
          preact: 'https://esm.sh/preact@10.19.6',
          preactHooks: 'https://esm.sh/preact@10.19.6/hooks',
          babel: 'https://esm.sh/@babel/standalone@7.23.6',
          twindCore: 'https://esm.sh/@twind/core@1.1.3',
          presetTailwind: 'https://esm.sh/@twind/preset-tailwind@1.1.4',
          presetAutoprefix: 'https://esm.sh/@twind/preset-autoprefix@1.0.7'
        }
      },
      {
        name: 'jsDelivr',
        urls: {
          preact: 'https://cdn.jsdelivr.net/npm/preact@10.19.6/+esm',
          preactHooks: 'https://cdn.jsdelivr.net/npm/preact@10.19.6/hooks/+esm',
          babel: 'https://cdn.jsdelivr.net/npm/@babel/standalone@7.23.6/+esm',
          twindCore: 'https://cdn.jsdelivr.net/npm/@twind/core@1.1.3/+esm',
          presetTailwind: 'https://cdn.jsdelivr.net/npm/@twind/preset-tailwind@1.1.4/+esm',
          presetAutoprefix: 'https://cdn.jsdelivr.net/npm/@twind/preset-autoprefix@1.0.7/+esm'
        }
      }
    ];

    const postToParent = (message) => window.parent.postMessage(message, PARENT_ORIGIN);

    // Lets templates request a span selection in the parent trace view.
    const selectSpan = (spanId) => { if (typeof spanId === 'string' && spanId) postToParent({ type: '${SELECT_SPAN_MESSAGE_TYPE}', spanId }); };

    class TemplateRenderer {
      constructor() {
        this.root = document.getElementById('root');
        this.templateCode = \`${escapedTemplateCode}\`;
        this.compiledCode = null;
        this.deps = null;
        this.ready = false;
      }
      
      showError(message, details = '') {
        this.root.innerHTML = \`
          <div class="error" role="alert">
            <strong>Template Error:</strong><br/>
            \${message}
            \${details ? \`<details style="margin-top: 0.5rem;"><summary>Details</summary><pre style="margin: 0.5rem 0; padding: 0.5rem; background: rgba(0,0,0,0.1); border-radius: 0.25rem; font-size: 0.875rem; overflow-x: auto;">\${details}</pre></details>\` : ''}
          </div>
        \`;
      }
      
      // Try each source as a whole set: mixing CDNs would load two copies of Preact and break hooks.
      // jsDelivr's hooks build imports /npm/preact@10.19.6/+esm, the same URL as its preact entry.
      async importFromSources() {
        const failures = [];
        for (const source of DEPENDENCY_SOURCES) {
          const { urls } = source;
          let timer;
          try {
            return await Promise.race([
              Promise.all([
                import(urls.preact),
                import(urls.preactHooks),
                import(urls.babel),
                import(urls.twindCore),
                import(urls.presetTailwind),
                import(urls.presetAutoprefix)
              ]),
              new Promise((_, reject) => {
                timer = setTimeout(() => reject(new Error('timed out after ' + DEPENDENCY_TIMEOUT_MS / 1000 + 's')), DEPENDENCY_TIMEOUT_MS);
              })
            ]);
          } catch (error) {
            failures.push(source.name + ': ' + (error?.message || error));
          } finally {
            clearTimeout(timer);
          }
        }
        throw new Error('Failed to load renderer libraries from every source (' + DEPENDENCY_SOURCES.map((s) => s.name).join(', ') + ').<br/>' + failures.join('<br/>'));
      }

      async loadDependencies() {
        const [preactModule, preactHooksModule, babelModule, twindCore, presetTailwind, presetAutoprefix] = await this.importFromSources();
        
        const core = twindCore.default || twindCore;
        const tailwind = presetTailwind.default || presetTailwind;
        const autoprefix = presetAutoprefix.default || presetAutoprefix;
        const { install, observe } = core;
        const tw = install({
          presets: [tailwind(), autoprefix()],
          theme: {
            extend: {
              colors: LAMINAR_THEME.colors,
              fontFamily: LAMINAR_THEME.fontFamily,
            },
          },
        });

        return {
          preact: preactModule,
          preactHooks: preactHooksModule,
          babel: babelModule.default || babelModule,
          twindObserve: observe,
          tw
        };
      }
      
      compileTemplate(babel) {
        const result = babel.transform(this.templateCode, {
          presets: [['react', { pragma: 'h', pragmaFrag: 'Fragment' }]]
        });
        return result.code;
      }
      
      buildTemplateFn() {
        const { preact, preactHooks } = this.deps;
        const { h, Fragment } = preact;
        const { useState, useEffect, useMemo, useRef, useCallback, useContext } = preactHooks;
        
        const templateFunction = new Function(
          'h', 'Fragment', 'useState', 'useEffect', 'useMemo', 'useRef', 'useCallback', 'useContext', 'selectSpan',
          'return ' + this.compiledCode
        )(h, Fragment, useState, useEffect, useMemo, useRef, useCallback, useContext, selectSpan);
        
        if (typeof templateFunction !== 'function') {
          throw new Error('Template must be a function');
        }
        
        return templateFunction;
      }

      renderWithData(data) {
        const { preact, twindObserve, tw } = this.deps;
        const { render, h } = preact;
        
        const element = h(this.templateFn, { data });
        if (!element) {
          throw new Error('Template function must return a valid element');
        }
        
        try { twindObserve(tw, this.root); } catch {}
        render(element, this.root);
      }
      
      async init() {
        // The parent cannot read this opaque-origin document, so report the height
        // of #root (not body, whose size is clamped to the iframe viewport).
        new ResizeObserver(() => {
          postToParent({ type: '${HEIGHT_MESSAGE_TYPE}', height: this.root.scrollHeight });
        }).observe(this.root);

        window.addEventListener('message', (event) => {
          if (event.source !== window.parent || !event.data) return;

          if (event.data.type === '${THEME_MESSAGE_TYPE}') {
            document.documentElement.setAttribute('data-theme', event.data.theme);
            return;
          }

          if (event.data.type !== '${MESSAGE_TYPE}' || !this.ready) return;
          try {
            this.renderWithData(event.data.payload);
          } catch (error) {
            this.showError(error.message || 'Render error', error.stack);
          }
        });

        try {
          this.deps = await this.loadDependencies();
          this.compiledCode = this.compileTemplate(this.deps.babel);
          this.templateFn = this.buildTemplateFn();
          this.ready = true;

          postToParent({ type: '${MESSAGE_TYPE}_READY' });
        } catch (error) {
          this.showError(error.message || 'Unknown error occurred', error.stack);
        }
      }
    }
    
    const renderer = new TemplateRenderer();
    renderer.init();
  </script>
</body>
</html>`;
};

const createErrorContent = (message: string, theme: AppTheme): string => `
<!DOCTYPE html>
<html lang="en" data-theme="${theme}">
<head>
  <meta charset="utf-8">
  <style>
    ${laminarIframeThemeCss()}
    body { margin: 0; padding: 1rem; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif; background: ${tokenCss("background")}; color: ${tokenCss("foreground")}; }
    .error { color: ${tokenCss("destructive-text")}; background: ${tokenCss("destructive", 0.08)}; padding: 1rem; border-radius: 0.375rem; border: 1px solid ${tokenCss("border")}; font-size: 0.875rem; }
  </style>
</head>
<body>
  <div class="error" role="alert">
    <strong>Setup Error:</strong><br/>
    ${message}
  </div>
</body>
</html>`;

const parseData = (data: any): any => {
  try {
    return typeof data === "string" ? JSON.parse(data) : data;
  } catch {
    return data;
  }
};

interface JsxRendererProps {
  code: string;
  data: any;
  className?: string;
  autoHeight?: boolean;
  onSelectSpan?: (spanId: string) => void;
}

const JsxRenderer = ({ code, data, className, autoHeight = false, onSelectSpan }: JsxRendererProps) => {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const pendingDataRef = useRef<any>(null);
  const iframeReadyRef = useRef(false);
  // Latest data, read by the [code] effect when the iframe (re)initializes so a
  // freshly-mounted iframe (e.g. after the empty-state → populated transition)
  // gets queued data even when `data` itself didn't change.
  const latestDataRef = useRef(data);
  const theme = useResolvedTheme();
  // Read by the [code] effect so a theme switch restyles in place instead of
  // rebuilding the iframe (which would reset the template's own state).
  const themeRef = useRef(theme);
  const autoHeightRef = useRef(autoHeight);

  // Keep the latest props available to the [code]-keyed message listener.
  // Declared before the [code] effect so it runs first on each commit.
  const onSelectSpanRef = useRef(onSelectSpan);
  useEffect(() => {
    onSelectSpanRef.current = onSelectSpan;
    latestDataRef.current = data;
    themeRef.current = theme;
    autoHeightRef.current = autoHeight;
  });

  useEffect(() => {
    const iframe = iframeRef.current;
    if (!iframe) return;

    iframeReadyRef.current = false;
    // Queue current data for this (re)initialized iframe's READY. The [data]
    // effect only fires on data change, so it misses the empty→populated mount.
    pendingDataRef.current = parseData(latestDataRef.current);

    const handleMessage = (event: MessageEvent) => {
      if (event.source !== iframe.contentWindow) return;
      if (event.data?.type === SELECT_SPAN_MESSAGE_TYPE && typeof event.data.spanId === "string") {
        onSelectSpanRef.current?.(event.data.spanId);
        return;
      }
      if (event.data?.type === HEIGHT_MESSAGE_TYPE) {
        const height = event.data.height;
        if (autoHeightRef.current && typeof height === "number" && Number.isFinite(height)) {
          // Set imperatively so re-renders don't clobber the measured value.
          iframe.style.height = `${Math.max(0, height)}px`;
        }
        return;
      }
      if (event.data?.type !== `${MESSAGE_TYPE}_READY`) return;
      iframeReadyRef.current = true;

      // Covers a theme switch while the srcdoc was still loading.
      iframe.contentWindow?.postMessage({ type: THEME_MESSAGE_TYPE, theme: themeRef.current }, FRAME_TARGET_ORIGIN);
      if (pendingDataRef.current !== null) {
        iframe.contentWindow?.postMessage({ type: MESSAGE_TYPE, payload: pendingDataRef.current }, FRAME_TARGET_ORIGIN);
      }
    };

    window.addEventListener("message", handleMessage);

    try {
      iframe.srcdoc = createIframeContent(normalizeTemplateCode(code), themeRef.current, window.location.origin);
    } catch (error) {
      iframe.srcdoc = createErrorContent(
        error instanceof Error ? error.message : "Failed to initialize template renderer",
        themeRef.current
      );
    }

    return () => window.removeEventListener("message", handleMessage);
  }, [code]);

  useEffect(() => {
    if (!iframeReadyRef.current) return;
    iframeRef.current?.contentWindow?.postMessage({ type: THEME_MESSAGE_TYPE, theme }, FRAME_TARGET_ORIGIN);
  }, [theme]);

  useEffect(() => {
    const iframe = iframeRef.current;
    if (!iframe) return;

    const parsedData = parseData(data);
    pendingDataRef.current = parsedData;

    if (iframeReadyRef.current) {
      iframe.contentWindow?.postMessage({ type: MESSAGE_TYPE, payload: parsedData }, FRAME_TARGET_ORIGIN);
    }
  }, [data]);

  // Nothing generated / written yet — show an empty state instead of a blank iframe.
  if (!code?.trim()) {
    return (
      <div className={cn("flex h-full w-full flex-col items-center justify-center gap-2 p-6 text-center", className)}>
        <Eye className="size-6 text-muted-foreground" />
        <h3 className="text-sm font-medium text-secondary-foreground">Nothing to preview yet</h3>
        <p className="max-w-xs text-xs text-muted-foreground">
          Generate a template or write your own in the Code tab to see a live preview.
        </p>
      </div>
    );
  }

  return (
    <iframe
      ref={iframeRef}
      className={cn("w-full", autoHeight ? null : "h-full", className)}
      style={{ contain: "layout style", isolation: "isolate" }}
      sandbox="allow-scripts"
      title="Template Preview"
      referrerPolicy="no-referrer"
      loading="lazy"
      aria-label="Template preview"
    />
  );
};

export default JsxRenderer;
