import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode } from 'react';
import {
  ActivityIndicator,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import {
  authorizeDeviceStream,
  type BrowserAction,
  type BrowserControlLease,
  type BrowserSession,
  type PortEntry,
} from '@mitsuro/api';
import { platformFetch } from '../../platform/fetch';
import type { WebViewProps } from 'react-native-webview';
import {
  ArrowLeft,
  ChevronDown,
  Keyboard,
  Monitor,
  Plus,
  RefreshCw,
  Smartphone,
  X,
} from 'lucide-react-native';

import { colors } from '@mitsuro/ui';
import { useConnection } from '../../hooks/useConnection';
import { useThemeContext } from '../../hooks/useTheme';
import { withBrowserStreamAuthQuery } from '../../platform/browser-stream-auth';
import { parseWorkspaceFileLink } from '../artifacts/artifactModel';
import {
  canAutoClaimBrowserControl,
  DEFAULT_BROWSER_LEASE_TTL_MS,
  isLocalLeaseStale,
  isSessionRunnable,
  resolveBrowserEmptyState,
  shouldPruneControlLease,
  withControlLease,
} from './atlasBrowserState';

const FALLBACK_BROWSER_URL = 'https://example.com';
const PREFERRED_DEV_PORTS = [5173, 3001, 4173, 8080, 8081, 4000, 8000];

interface WebViewHandle {
  injectJavaScript?: (script: string) => void;
}

function createBrowserClientId(): string {
  return `mitsuro-mobile-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

// Keep one logical client identity for the running app instance so closing and
// reopening the workbench does not appear as "Controlled elsewhere" against
// itself while its previous lease finishes expiring.
const APP_BROWSER_CLIENT_ID = createBrowserClientId();

function escapeJsString(value: string): string {
  return JSON.stringify(value).replace(/</g, '\\u003c');
}

function currentWebPort(): number | null {
  if (Platform.OS !== 'web' || typeof window === 'undefined') return null;
  return Number(window.location.port || (window.location.protocol === 'https:' ? 443 : 80));
}

let NativeWebView: React.ComponentType<WebViewProps> | null = null;
if (Platform.OS !== 'web') {
  try {
    NativeWebView = require('react-native-webview').default as React.ComponentType<WebViewProps>;
  } catch {
    NativeWebView = null;
  }
}

function defaultBrowserAddress(
  serverUrl: string | null,
  discoveredPorts: PortEntry[] = [],
): string {
  if (Platform.OS === 'web' && typeof window !== 'undefined' && window.location.origin) {
    return window.location.origin;
  }
  for (const preferred of PREFERRED_DEV_PORTS) {
    if (discoveredPorts.some((entry) => entry.port === preferred && entry.active && entry.is_previewable_http)) {
      return addressForPort(preferred, serverUrl);
    }
  }
  return FALLBACK_BROWSER_URL;
}

function addressForPort(port: number, serverUrl: string | null): string {
  if (Platform.OS === 'web' && typeof window !== 'undefined') {
    if (currentWebPort() === port) return window.location.origin;
  }

  if (serverUrl) {
    try {
      const server = new URL(serverUrl);
      const serverPort = Number(server.port || (server.protocol === 'https:' ? 443 : 80));
      if (serverPort === port) return server.origin;
    } catch {
      // A discovered previewable port is still reachable from server-side Chromium.
    }
  }

  return `http://127.0.0.1:${port}`;
}

function workspacePreviewUrl(filePath: string, serverUrl: string | null): string | null {
  if (!serverUrl) return null;
  try {
    const server = new URL(serverUrl);
    const port = server.port || (server.protocol === 'https:' ? '443' : '80');
    return `http://127.0.0.1:${port}/api/files/preview?path=${encodeURIComponent(filePath)}`;
  } catch {
    return null;
  }
}

function normalizeBrowserAddress(raw: string, fallback: string, serverUrl: string | null): string {
  const input = raw.trim();
  if (!input) return fallback;
  if (input === 'about:blank' || /^https?:\/\//i.test(input)) return input;
  const linkedPath = parseWorkspaceFileLink(input);
  if (linkedPath) {
    return workspacePreviewUrl(linkedPath, serverUrl) ?? fallback;
  }
  if (input.startsWith('/') || /^[^/\s]+\.(?:html?|svg)$/i.test(input)) {
    return workspacePreviewUrl(input, serverUrl) ?? fallback;
  }
  const localPort = input.match(/^:(\d+)(\/.*)?$/);
  if (localPort) return `${addressForPort(Number(localPort[1]), serverUrl)}${localPort[2] ?? ''}`;
  if (/^(?:localhost|127\.0\.0\.1)(?::\d+)?(?:\/|$)/i.test(input)) return `http://${input}`;
  return `https://${input}`;
}

function browserTabLabel(session: BrowserSession): string {
  const title = session.title?.trim();
  if (title && title.toLowerCase() !== 'browser') return title;
  if (!session.url || session.url === 'about:blank') return 'Browser';
  try {
    const url = new URL(session.url);
    if (url.pathname === '/api/files/preview') {
      const previewPath = url.searchParams.get('path');
      if (previewPath) {
        const name = previewPath.split('/').pop();
        if (name) return name;
      }
    }
    if (url.hostname === '127.0.0.1' || url.hostname === 'localhost') {
      return url.port ? `Local :${url.port}` : 'Local';
    }
    return url.port ? `${url.hostname}:${url.port}` : url.hostname;
  } catch {
    return title || 'Browser';
  }
}

function browserErrorMessage(cause: unknown, fallback: string): string {
  const message = cause instanceof Error ? cause.message : fallback;
  if (
    message.includes("Unexpected token '<'") ||
    message.includes('API 404:')
  ) {
    return 'Browser service is waiting for the updated Mitsuro runtime.';
  }
  return message;
}

function safeCssColor(color: string, fallback: string): string {
  const trimmed = color.trim();
  return /^(?:#[0-9a-fA-F]{3,8}|(?:rgb|rgba|hsl|hsla)\([0-9.,%\s/]+\))$/.test(trimmed)
    ? trimmed
    : fallback;
}

interface StreamDocumentOptions {
  url: string;
  interactive: boolean;
  backgroundColor: string;
  mutedColor: string;
  accentColor: string;
}

function streamDocument({
  url,
  interactive,
  backgroundColor,
  mutedColor,
  accentColor,
}: StreamDocumentOptions): string {
  const encodedUrl = escapeJsString(url);
  const encodedInteractive = interactive ? 'true' : 'false';
  const bg = safeCssColor(backgroundColor, '#0e0e11');
  const muted = safeCssColor(mutedColor, '#9e98a3');
  const accent = safeCssColor(accentColor, '#d97757');
  return `<!doctype html>
<html><head><meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<style>
:root{--bg:${bg};--muted:${muted};--accent:${accent}}
html,body,#surface{margin:0;width:100%;height:100%;overflow:hidden;background:var(--bg);touch-action:none}
#frame{width:100%;height:100%;object-fit:contain;object-position:center top;display:block;opacity:0;transition:opacity 140ms ease-out;user-select:none;-webkit-user-select:none}
#status{position:fixed;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;background:var(--bg);color:var(--muted);font:13px/1.4 system-ui;pointer-events:none;padding:16px;text-align:center}
#status.scrim{background:rgba(14,14,17,0.78);color:#f3eff5}
#spinner{width:18px;height:18px;border:2px solid rgba(158,152,163,0.28);border-top-color:var(--accent);border-radius:50%;animation:spin 0.8s linear infinite}
@keyframes spin{to{transform:rotate(360deg)}}
#retry{display:none;pointer-events:auto;margin-top:4px;padding:7px 16px;border-radius:9px;border:1px solid var(--accent);background:rgba(255,255,255,0.06);color:inherit;font:600 13px system-ui;cursor:pointer}
#badge{position:fixed;left:50%;bottom:14px;transform:translateX(-50%);display:none;align-items:center;gap:7px;padding:6px 12px;border-radius:999px;background:rgba(14,14,17,0.82);color:#e6e1eb;font:500 12px system-ui;pointer-events:none;box-shadow:0 4px 16px rgba(0,0,0,0.35)}
#keyboard{position:fixed;left:-1000px;top:-1000px;width:1px;height:1px;opacity:0}
</style></head><body><div id="surface"><img id="frame" alt=""><div id="status"><div id="spinner"></div><div id="status-text">Connecting to Browser…</div><button id="retry" type="button">Reconnect</button></div><div id="badge">Reconnecting…</div><textarea id="keyboard" autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false"></textarea></div>
<script>
let interactive=${encodedInteractive};let currentUrl=${encodedUrl};let socket=null,latest=null,meta=null,gotFrame=false,generation=0,reconnectTimer=null,reconnectAttempts=0;const MAX_RECONNECTS=6;
const frame=document.getElementById('frame');const status=document.getElementById('status');const statusText=document.getElementById('status-text');const spinner=document.getElementById('spinner');const retryBtn=document.getElementById('retry');const badge=document.getElementById('badge');const surface=document.getElementById('surface');const keyboard=document.getElementById('keyboard');
const send=(value)=>socket&&socket.readyState===1&&socket.send(JSON.stringify(value));
const mutate=(value)=>interactive&&send(value);
window.__mitsuroFocusKeyboard=()=>{if(interactive)keyboard.focus()};
const clearReconnect=()=>{if(reconnectTimer){clearTimeout(reconnectTimer);reconnectTimer=null}};
const setOverlay=(text,showSpinner,showRetry,scrim)=>{statusText.textContent=text;spinner.style.display=showSpinner?'block':'none';retryBtn.style.display=showRetry?'inline-flex':'none';status.className=scrim?'scrim':'';status.style.display='flex'};
const setBadge=(text)=>{if(text){badge.textContent=text;badge.style.display='flex'}else{badge.style.display='none'}};
const connect=(preserveFrame)=>{
  clearReconnect();
  const gen=++generation;
  if(socket){socket.onopen=socket.onerror=socket.onclose=socket.onmessage=null;try{socket.close()}catch{}socket=null}
  if(!preserveFrame&&!gotFrame){setOverlay('Connecting to Browser…',true,false,false)}
  const ws=new WebSocket(currentUrl);
  socket=ws;
  ws.onopen=()=>{if(gen!==generation)return;setBadge('');if(!gotFrame)setOverlay('Loading page…',true,false,false);send({type:'config',pacing:'ack',maxFps:24})};
  ws.onerror=()=>{};
  ws.onclose=()=>{if(gen!==generation)return;scheduleReconnect()};
  ws.onmessage=(event)=>{if(gen!==generation)return;try{const value=JSON.parse(event.data);if(value.type==='frame'){reconnectAttempts=0;setBadge('');latest=value;meta=value.metadata||null;frame.src='data:image/jpeg;base64,'+value.data}}catch{}};
};
const scheduleReconnect=()=>{
  clearReconnect();
  if(reconnectAttempts<MAX_RECONNECTS){
    const delay=Math.min(4000,350*Math.pow(2,reconnectAttempts));
    reconnectAttempts+=1;
    if(gotFrame){setBadge('Reconnecting…')}else{setOverlay(reconnectAttempts>1?'Reconnecting to Browser…':'Connecting to Browser…',true,false,false)}
    reconnectTimer=setTimeout(()=>connect(gotFrame),delay);
  }else{
    setBadge('');
    setOverlay(gotFrame?'Browser stream disconnected':'Browser stream unavailable',false,true,gotFrame);
  }
};
retryBtn.addEventListener('click',()=>{reconnectAttempts=0;connect(gotFrame)});
window.__mitsuroConfigure=(nextUrl,nextInteractive,nextBg,nextMuted,nextAccent)=>{
  if(nextBg)document.documentElement.style.setProperty('--bg',nextBg);
  if(nextMuted)document.documentElement.style.setProperty('--muted',nextMuted);
  if(nextAccent)document.documentElement.style.setProperty('--accent',nextAccent);
  interactive=Boolean(nextInteractive);
  if(nextUrl&&nextUrl!==currentUrl){currentUrl=nextUrl;reconnectAttempts=0;connect(gotFrame)}
};
window.addEventListener('message',(event)=>{
  if(event.source!==window.parent)return;
  if(window.location.origin&&window.location.origin!=='null'&&event.origin!==window.location.origin)return;
  const data=event.data;
  if(!data||typeof data!=='object')return;
  if(data.type==='mitsuro-stream-config'){window.__mitsuroConfigure(data.url,data.interactive,data.backgroundColor,data.mutedColor,data.accentColor)}
  else if(data.type==='mitsuro-focus-keyboard'){window.__mitsuroFocusKeyboard()}
});
window.addEventListener('pagehide',()=>{generation++;clearReconnect();if(socket){try{socket.close()}catch{}socket=null}});
frame.onload=()=>{if(!gotFrame){gotFrame=true;frame.style.opacity='1';status.style.display='none'}if(latest)send({type:'ack',seq:latest.seq})};
frame.onerror=()=>{if(latest)send({type:'ack',seq:latest.seq})};
const renderedRect=()=>{const box=surface.getBoundingClientRect();const nw=frame.naturalWidth||meta?.deviceWidth||box.width;const nh=frame.naturalHeight||meta?.deviceHeight||box.height;if(!nw||!nh||!box.width||!box.height)return box;const scale=Math.min(box.width/nw,box.height/nh);const rw=nw*scale;const rh=nh*scale;return{left:box.left+(box.width-rw)/2,top:box.top,width:rw,height:rh}};
const point=(touch)=>{const rect=renderedRect();const rx=Math.max(0,Math.min(1,(touch.clientX-rect.left)/rect.width));const ry=Math.max(0,Math.min(1,(touch.clientY-rect.top)/rect.height));return{x:rx*(meta?.deviceWidth||rect.width),y:ry*(meta?.deviceHeight||rect.height)}};
surface.addEventListener('touchstart',(event)=>{if(!interactive)return;event.preventDefault();mutate({type:'input_touch',eventType:'touchStart',touchPoints:[...event.touches].map(point)})},{passive:false});
surface.addEventListener('touchmove',(event)=>{if(!interactive)return;event.preventDefault();mutate({type:'input_touch',eventType:'touchMove',touchPoints:[...event.touches].map(point)})},{passive:false});
surface.addEventListener('touchend',(event)=>{if(!interactive)return;event.preventDefault();mutate({type:'input_touch',eventType:'touchEnd',touchPoints:[...event.touches].map(point)})},{passive:false});
keyboard.addEventListener('beforeinput',(event)=>{if(interactive&&event.data){for(const key of event.data){mutate({type:'input_keyboard',eventType:'keyDown',key,text:key});mutate({type:'input_keyboard',eventType:'keyUp',key})}keyboard.value=''}});
keyboard.addEventListener('keydown',(event)=>{if(interactive&&event.key.length>1){event.preventDefault();mutate({type:'input_keyboard',eventType:'keyDown',key:event.key,code:event.code});mutate({type:'input_keyboard',eventType:'keyUp',key:event.key,code:event.code})}});
const mousePoint=(event)=>{const rect=renderedRect();const rx=Math.max(0,Math.min(1,(event.clientX-rect.left)/rect.width));const ry=Math.max(0,Math.min(1,(event.clientY-rect.top)/rect.height));return{x:rx*(meta?.deviceWidth||rect.width),y:ry*(meta?.deviceHeight||rect.height)}};
surface.addEventListener('pointerdown',(event)=>{if(!interactive||event.pointerType==='touch')return;event.preventDefault();keyboard.focus();const point=mousePoint(event);mutate({type:'input_mouse',eventType:'mousePressed',...point,button:event.button===2?'right':event.button===1?'middle':'left',clickCount:1})});
surface.addEventListener('pointermove',(event)=>{if(!interactive||event.pointerType==='touch')return;const point=mousePoint(event);mutate({type:'input_mouse',eventType:'mouseMoved',...point,button:'none'})});
surface.addEventListener('pointerup',(event)=>{if(!interactive||event.pointerType==='touch')return;const point=mousePoint(event);mutate({type:'input_mouse',eventType:'mouseReleased',...point,button:event.button===2?'right':event.button===1?'middle':'left',clickCount:1})});
surface.addEventListener('wheel',(event)=>{if(!interactive)return;event.preventDefault();const point=mousePoint(event);mutate({type:'input_mouse',eventType:'mouseWheel',...point,deltaX:event.deltaX,deltaY:event.deltaY})},{passive:false});
connect(false);
</script></body></html>`;
}

interface AtlasStreamConfig {
  streamUrl: string;
  interactive: boolean;
  backgroundColor: string;
  mutedColor: string;
  accentColor: string;
}

function AtlasStream({
  streamUrl,
  interactive,
  backgroundColor,
  mutedColor,
  accentColor,
  serverUrl,
  webViewRef,
}: AtlasStreamConfig & {
  serverUrl: string | null;
  webViewRef: React.MutableRefObject<WebViewHandle | null>;
}) {
  // Capture the initial document once per mounted tab key so viewer->controller
  // upgrades and theme updates apply in place without destroying the WebView or
  // flashing a blank frame.
  const [initialHtml] = useState(() =>
    streamDocument({
      url: streamUrl,
      interactive,
      backgroundColor,
      mutedColor,
      accentColor,
    }),
  );
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const loadedRef = useRef(false);
  const appliedConfigRef = useRef<AtlasStreamConfig>({
    streamUrl,
    interactive,
    backgroundColor,
    mutedColor,
    accentColor,
  });
  const latestConfigRef = useRef<AtlasStreamConfig>(appliedConfigRef.current);
  latestConfigRef.current = {
    streamUrl,
    interactive,
    backgroundColor,
    mutedColor,
    accentColor,
  };

  const syncConfig = useCallback(() => {
    if (!loadedRef.current) return;
    const next = latestConfigRef.current;
    const applied = appliedConfigRef.current;
    if (
      next.streamUrl === applied.streamUrl &&
      next.interactive === applied.interactive &&
      next.backgroundColor === applied.backgroundColor &&
      next.mutedColor === applied.mutedColor &&
      next.accentColor === applied.accentColor
    ) {
      return;
    }
    const bg = safeCssColor(next.backgroundColor, '#0e0e11');
    const muted = safeCssColor(next.mutedColor, '#9e98a3');
    const accent = safeCssColor(next.accentColor, '#d97757');
    if (Platform.OS === 'web') {
      const targetOrigin =
        typeof window !== 'undefined' &&
        window.location.origin &&
        window.location.origin !== 'null'
          ? window.location.origin
          : '*';
      iframeRef.current?.contentWindow?.postMessage(
        {
          type: 'mitsuro-stream-config',
          url: next.streamUrl,
          interactive: next.interactive,
          backgroundColor: bg,
          mutedColor: muted,
          accentColor: accent,
        },
        targetOrigin,
      );
    } else {
      webViewRef.current?.injectJavaScript?.(
        `window.__mitsuroConfigure && window.__mitsuroConfigure(${escapeJsString(next.streamUrl)}, ${next.interactive ? 'true' : 'false'}, ${escapeJsString(bg)}, ${escapeJsString(muted)}, ${escapeJsString(accent)}); true;`,
      );
    }
    appliedConfigRef.current = next;
  }, [webViewRef]);

  useEffect(() => {
    syncConfig();
  }, [accentColor, backgroundColor, interactive, mutedColor, streamUrl, syncConfig]);

  const handleLoaded = useCallback(() => {
    loadedRef.current = true;
    syncConfig();
  }, [syncConfig]);

  if (Platform.OS === 'web') {
    return (
      <div style={{ width: '100%', height: '100%', backgroundColor }}>
        <iframe
          ref={iframeRef}
          srcDoc={initialHtml}
          onLoad={handleLoaded}
          sandbox="allow-scripts allow-same-origin"
          title="Mitsuro browser"
          style={{
            width: '100%',
            height: '100%',
            border: 'none',
            display: 'block',
            backgroundColor,
          }}
        />
      </div>
    );
  }

  if (!NativeWebView) return null;
  const WebViewComp = NativeWebView as React.ComponentType<
    WebViewProps & { ref?: React.Ref<WebViewHandle> }
  >;
  return (
    <WebViewComp
      ref={webViewRef}
      source={{ html: initialHtml, baseUrl: serverUrl ?? undefined }}
      onLoadEnd={handleLoaded}
      containerStyle={{ backgroundColor }}
      style={[styles.webview, { backgroundColor }]}
      javaScriptEnabled
      domStorageEnabled={false}
      originWhitelist={['*']}
      mixedContentMode="compatibility"
      allowsInlineMediaPlayback
    />
  );
}

function DraggableTabStrip({ children }: { children: ReactNode }) {
  const stripRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef({
    active: false,
    captured: false,
    moved: false,
    pointerId: -1,
    startX: 0,
    scrollLeft: 0,
  });

  if (Platform.OS === 'web') {
    const beginDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.pointerType === 'touch' || event.button !== 0 || !stripRef.current) return;
      dragRef.current = {
        active: true,
        captured: false,
        moved: false,
        pointerId: event.pointerId,
        startX: event.clientX,
        scrollLeft: stripRef.current.scrollLeft,
      };
    };
    const moveDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
      if (!dragRef.current.active || !stripRef.current) return;
      const delta = event.clientX - dragRef.current.startX;
      if (Math.abs(delta) <= 4 && !dragRef.current.moved) return;
      if (!dragRef.current.captured) {
        event.currentTarget.setPointerCapture(event.pointerId);
        dragRef.current.captured = true;
      }
      dragRef.current.moved = true;
      event.preventDefault();
      stripRef.current.scrollLeft = dragRef.current.scrollLeft - delta;
    };
    const endDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
      dragRef.current.active = false;
      if (dragRef.current.captured && event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      dragRef.current.captured = false;
    };
    const stripStyle: CSSProperties = {
      flex: 1,
      minWidth: 0,
      display: 'flex',
      alignItems: 'center',
      gap: 5,
      overflowX: 'auto',
      overflowY: 'hidden',
      scrollbarWidth: 'none',
      touchAction: 'pan-x',
      cursor: 'grab',
      paddingRight: 5,
    };
    return (
      <div
        ref={stripRef}
        style={stripStyle}
        onPointerDown={beginDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onClickCapture={(event) => {
          if (!dragRef.current.moved) return;
          event.preventDefault();
          event.stopPropagation();
          dragRef.current.moved = false;
        }}
      >
        {children}
      </div>
    );
  }

  return (
    <ScrollView
      horizontal
      style={styles.tabScroller}
      showsHorizontalScrollIndicator={false}
      contentContainerStyle={styles.tabs}
    >
      {children}
    </ScrollView>
  );
}

export function AtlasMobileSurface({ visible }: { visible: boolean }) {
  const { theme } = useThemeContext();
  const { client, serverUrl, serverToken } = useConnection();
  const t = theme.colors;
  const browserClientId = APP_BROWSER_CLIENT_ID;
  const controlLeases = useRef(new Map<string, BrowserControlLease>());
  const leaseRenewedAtRef = useRef(new Map<string, number>());
  const leaseTtlMsRef = useRef(DEFAULT_BROWSER_LEASE_TTL_MS);
  const webViewRef = useRef<WebViewHandle | null>(null);
  const mountedRef = useRef(true);
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const [controlRevision, setControlRevision] = useState(0);
  const [sessions, setSessions] = useState<BrowserSession[]>([]);
  const [ports, setPorts] = useState<PortEntry[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;
  const [address, setAddress] = useState('');
  const [busy, setBusy] = useState(false);
  const [bootstrapping, setBootstrapping] = useState(true);
  const [claimingSessionId, setClaimingSessionId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const loadedRef = useRef(false);
  const [available, setAvailable] = useState(false);
  const [portsOpen, setPortsOpen] = useState(false);
  const autoOpenedRef = useRef(false);
  const addressEditedRef = useRef(false);
  const addressFocusedRef = useRef(false);
  const refreshSeqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const setControlLease = useCallback((sessionId: string, lease: BrowserControlLease | null) => {
    const current = controlLeases.current.get(sessionId);
    if (lease) {
      controlLeases.current.set(sessionId, lease);
      leaseRenewedAtRef.current.set(sessionId, Date.now());
    } else {
      controlLeases.current.delete(sessionId);
      leaseRenewedAtRef.current.delete(sessionId);
    }
    if (current !== lease) setControlRevision((revision) => revision + 1);
  }, []);

  const selected = sessions.find((session) => session.id === selectedId) ?? sessions[0] ?? null;
  const selectedLease = selected ? controlLeases.current.get(selected.id) ?? null : null;
  const selectedLeaseFresh = Boolean(
    selected &&
      selectedLease &&
      !isLocalLeaseStale(
        leaseRenewedAtRef.current.get(selected.id),
        Date.now(),
        leaseTtlMsRef.current,
      ),
  );
  // If we held a lease before switching away to another tab and it aged past
  // the server TTL while hidden, wait for refresh() to renew or prune it before
  // opening the WebSocket so we never connect with an expired lease token.
  const awaitingFreshLease = Boolean(selected && selectedLease && !selectedLeaseFresh);
  const hasSelectedControl = Boolean(
    selectedLease &&
      selectedLease.client_id === browserClientId &&
      selectedLease.resource_id === selected?.id &&
      selected?.controller?.client_id === browserClientId,
  );

  const takeControl = useCallback(async (session: BrowserSession) => {
    if (!client) return null;
    const response = await client.takeBrowserControl(session.id, browserClientId);
    // Lease tokens live only in this mounted surface's in-memory map. They are
    // never written to storage, diagnostics, URLs other than the scoped stream,
    // or error messages.
    setControlLease(session.id, response.lease);
    if (mountedRef.current) {
      setSessions((current) =>
        current.map((item) => (item.id === session.id ? withControlLease(item, response.lease) : item)),
      );
    }
    return response.lease;
  }, [browserClientId, client, setControlLease]);

  const refresh = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    const isCurrent = () => mountedRef.current && seq === refreshSeqRef.current;
    if (!client) {
      setBootstrapping(false);
      return;
    }
    if (!loadedRef.current) {
      setBootstrapping(true);
    }
    const portsRequest = client.getPorts().catch(() => null);
    let previewablePorts: PortEntry[] = [];
    try {
      const [response, portResponse] = await Promise.all([
        client.listBrowserSessions(),
        portsRequest,
      ]);
      if (!isCurrent()) return;

      if (response.capability.control_lease_ttl_seconds > 0) {
        leaseTtlMsRef.current = response.capability.control_lease_ttl_seconds * 1000;
      }
      previewablePorts =
        portResponse?.ports.filter(
          (port) => port.active && (port.is_previewable_http || currentWebPort() === port.port),
        ) ?? [];
      setPorts(previewablePorts);
      setAvailable(response.capability.available);

      const liveSessions = new Map(response.sessions.map((session) => [session.id, session]));
      let leasesChanged = false;
      for (const [sessionId, lease] of controlLeases.current) {
        if (shouldPruneControlLease(liveSessions.get(sessionId), lease, browserClientId)) {
          controlLeases.current.delete(sessionId);
          leaseRenewedAtRef.current.delete(sessionId);
          leasesChanged = true;
        }
      }
      if (leasesChanged) setControlRevision((revision) => revision + 1);

      let nextSessions = response.sessions;
      const targetId =
        selectedIdRef.current && liveSessions.has(selectedIdRef.current)
          ? selectedIdRef.current
          : nextSessions[0]?.id ?? null;
      const targetSession = targetId ? liveSessions.get(targetId) ?? null : null;

      if (targetSession) {
        const cachedLease = controlLeases.current.get(targetSession.id) ?? null;
        const leaseStale =
          !cachedLease ||
          isLocalLeaseStale(
            leaseRenewedAtRef.current.get(targetSession.id),
            Date.now(),
            leaseTtlMsRef.current,
          );
        if (canAutoClaimBrowserControl(targetSession, browserClientId) && leaseStale) {
          const session = targetSession;
          try {
            const claim = await client.takeBrowserControl(session.id, browserClientId);
            if (!isCurrent()) return;
            setControlLease(session.id, claim.lease);
            nextSessions = nextSessions.map((item) =>
              item.id === session.id ? withControlLease(item, claim.lease) : item,
            );
          } catch {
            // If another client claimed control concurrently, fall through into
            // honest observer mode without failing the refresh.
          }
        }
        const finalTarget =
          nextSessions.find((item) => item.id === targetId) ?? nextSessions[0] ?? null;
        setSessions(nextSessions);
        setSelectedId(finalTarget?.id ?? null);
        setError(
          response.capability.available
            ? null
            : response.capability.reason ?? 'Browser is unavailable.',
        );
        if (!addressFocusedRef.current && !addressEditedRef.current && finalTarget?.url) {
          setAddress(finalTarget.url);
        }
        loadedRef.current = true;
        setLoaded(true);
        setBootstrapping(false);
        return;
      }

      // No existing tabs on the server: resolve initial address from live ports
      // and launch the initial interactive tab directly in this bootstrap pass.
      const initialUrl = defaultBrowserAddress(serverUrl, previewablePorts);
      setSessions([]);
      setSelectedId(null);
      if (!addressFocusedRef.current && !addressEditedRef.current) {
        setAddress(initialUrl);
      }
      setError(
        response.capability.available
          ? null
          : response.capability.reason ?? 'Browser is unavailable.',
      );
      loadedRef.current = true;
      setLoaded(true);

      if (response.capability.available && !autoOpenedRef.current && visibleRef.current) {
        autoOpenedRef.current = true;
        setBusy(true);
        setBootstrapping(true);
        try {
          let session = await client.createBrowserSession({
            title: 'Browser',
            kind: 'interactive',
            url: initialUrl,
            launch_local: true,
          });
          if (!isCurrent()) return;
          if (isSessionRunnable(session)) {
            try {
              const claim = await client.takeBrowserControl(session.id, browserClientId);
              if (!isCurrent()) return;
              setControlLease(session.id, claim.lease);
              session = withControlLease(session, claim.lease);
            } catch (cause) {
              setError(browserErrorMessage(cause, 'Browser opened in observer mode.'));
            }
          } else if (session.last_error) {
            setError(session.last_error);
          }
          setSessions([session]);
          setSelectedId(session.id);
          if (!addressFocusedRef.current && !addressEditedRef.current && session.url) {
            setAddress(session.url);
          }
        } catch (cause) {
          if (isCurrent()) {
            setError(browserErrorMessage(cause, 'Could not start Browser.'));
          }
        } finally {
          if (isCurrent()) {
            setBusy(false);
            setBootstrapping(false);
          }
        }
        return;
      }

      setBootstrapping(false);
    } catch (cause) {
      const portResponse = await portsRequest;
      if (!isCurrent()) return;
      previewablePorts =
        portResponse?.ports.filter(
          (port) => port.active && (port.is_previewable_http || currentWebPort() === port.port),
        ) ?? [];
      setPorts(previewablePorts);
      setError(browserErrorMessage(cause, 'Could not load Browser sessions.'));
      setAvailable(false);
      loadedRef.current = true;
      setLoaded(true);
      setBootstrapping(false);
    }
  }, [browserClientId, client, serverUrl, setControlLease]);

  useEffect(() => {
    if (!visible) return;
    void refresh();
  }, [refresh, visible]);

  const takeSelectedControl = useCallback(async () => {
    if (!selected || !client) return;
    setBusy(true);
    setError(null);
    try {
      await takeControl(selected);
    } catch (cause) {
      setControlLease(selected.id, null);
      setError(browserErrorMessage(cause, 'Could not take Browser control.'));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [client, selected, setControlLease, takeControl]);

  const navigateTo = useCallback(async (nextAddress: string, newTab = false) => {
    if (!client) return;
    setBusy(true);
    setError(null);
    addressEditedRef.current = false;
    try {
      const url = normalizeBrowserAddress(
        nextAddress,
        defaultBrowserAddress(serverUrl, ports),
        serverUrl,
      );
      setAddress(url);
      let session: BrowserSession;
      if (!newTab && selected && isSessionRunnable(selected)) {
        if (!selectedLease || !hasSelectedControl) {
          throw new Error('Observer mode · choose Take control before navigating.');
        }
        await client.heartbeatBrowserSession(
          selected.id,
          'controller',
          browserClientId,
          selectedLease,
        );
        leaseRenewedAtRef.current.set(selected.id, Date.now());
        const response = await client.runBrowserActions(
          selected.id,
          selectedLease,
          [{ type: 'navigate', url }],
        );
        if (!response.ok) throw new Error('Browser could not open that address.');
        session = await client.getBrowserSession(selected.id);
      } else {
        session = await client.createBrowserSession({
          title: 'Browser',
          kind: 'interactive',
          url,
          launch_local: true,
        });
        if (isSessionRunnable(session)) {
          try {
            const response = await client.takeBrowserControl(session.id, browserClientId);
            setControlLease(session.id, response.lease);
            session = withControlLease(session, response.lease);
          } catch (cause) {
            setError(browserErrorMessage(cause, 'Browser opened in observer mode.'));
          }
        } else if (session.last_error) {
          setError(session.last_error);
        }
      }
      if (!mountedRef.current) return;
      setSessions((current) => [session, ...current.filter((item) => item.id !== session.id)]);
      setSelectedId(session.id);
      if (session.url) setAddress(session.url);
    } catch (cause) {
      if (mountedRef.current) {
        setError(browserErrorMessage(cause, 'Could not open that address.'));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [
    browserClientId,
    client,
    hasSelectedControl,
    ports,
    selected,
    selectedLease,
    serverUrl,
    setControlLease,
  ]);

  const selectTab = useCallback((session: BrowserSession) => {
    setSelectedId(session.id);
    addressEditedRef.current = false;
    if (session.url) setAddress(session.url);
    setPortsOpen(false);
    if (!client || !canAutoClaimBrowserControl(session, browserClientId)) return;
    const cachedLease = controlLeases.current.get(session.id);
    const leaseFresh =
      cachedLease &&
      !isLocalLeaseStale(
        leaseRenewedAtRef.current.get(session.id),
        Date.now(),
        leaseTtlMsRef.current,
      );
    if (leaseFresh) return;
    setClaimingSessionId(session.id);
    void takeControl(session)
      .catch(() => {
        // Leave tab in observer mode if another client took control first.
      })
      .finally(() => {
        if (mountedRef.current) {
          setClaimingSessionId((current) => (current === session.id ? null : current));
        }
      });
  }, [browserClientId, client, takeControl]);

  const closeTab = useCallback(async (session: BrowserSession) => {
    if (!client) return;
    setError(null);
    try {
      if (isSessionRunnable(session)) {
        const cachedLease = controlLeases.current.get(session.id) ?? null;
        const leaseFresh =
          cachedLease !== null &&
          cachedLease.client_id === browserClientId &&
          !isLocalLeaseStale(
            leaseRenewedAtRef.current.get(session.id),
            Date.now(),
            leaseTtlMsRef.current,
          );
        let activeLease: BrowserControlLease;
        if (leaseFresh) {
          activeLease = cachedLease;
        } else if (canAutoClaimBrowserControl(session, browserClientId)) {
          activeLease = (await client.takeBrowserControl(session.id, browserClientId)).lease;
        } else {
          throw new Error('Observer mode · take control before ending this Browser session.');
        }
        await client.stopBrowserSession(session.id, activeLease);
      }
      setControlLease(session.id, null);
      const remaining = sessions.filter((item) => item.id !== session.id);
      const closingSelectedTab = selectedId === session.id;
      setSessions(remaining);
      if (closingSelectedTab) {
        if (remaining[0]) {
          selectTab(remaining[0]);
        } else {
          addressEditedRef.current = false;
          setSelectedId(null);
          setAddress(defaultBrowserAddress(serverUrl, ports));
        }
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not close Browser tab.');
      await refresh();
    }
  }, [browserClientId, client, ports, refresh, selectTab, selectedId, serverUrl, sessions, setControlLease]);

  const openPort = useCallback((port: PortEntry) => {
    setPortsOpen(false);
    void navigateTo(addressForPort(port.port, serverUrl), true);
  }, [navigateTo, serverUrl]);

  const openAddress = useCallback(() => navigateTo(address), [address, navigateTo]);

  useEffect(() => {
    if (!visible || !client || !selected?.id || awaitingFreshLease) return;
    let disposed = false;
    const sessionId = selected.id;
    const heartbeat = async () => {
      const lease = controlLeases.current.get(sessionId);
      try {
        const session = await client.heartbeatBrowserSession(
          sessionId,
          lease ? 'controller' : 'viewer',
          browserClientId,
          lease,
        );
        if (disposed || controlLeases.current.get(sessionId) !== lease) return;
        if (lease) {
          leaseRenewedAtRef.current.set(sessionId, Date.now());
        }
        setSessions((current) =>
          current.map((item) => (item.id === session.id ? session : item)),
        );
        if (
          session.id === selectedIdRef.current &&
          session.url &&
          !addressFocusedRef.current &&
          !addressEditedRef.current
        ) {
          setAddress(session.url);
        }
      } catch (cause) {
        if (!disposed && lease && controlLeases.current.get(sessionId) === lease) {
          setControlLease(sessionId, null);
          setError(browserErrorMessage(cause, 'Browser control lease ended.'));
        }
      }
    };
    const renewedAt = leaseRenewedAtRef.current.get(sessionId);
    const recentlyRenewed =
      controlLeases.current.has(sessionId) &&
      renewedAt !== undefined &&
      Date.now() - renewedAt < 2_500;
    if (!recentlyRenewed) {
      void heartbeat();
    }
    // Server control leases expire after 15 seconds. Renew well inside that
    // window so ordinary timer jitter or one slow request cannot demote an
    // active controller before its first periodic heartbeat.
    const timer = setInterval(() => void heartbeat(), 5_000);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [awaitingFreshLease, browserClientId, client, selected?.id, setControlLease, visible]);

  const runNavigationAction = useCallback(async (action: BrowserAction) => {
    if (!client || !selected) return;
    setBusy(true);
    setError(null);
    addressEditedRef.current = false;
    try {
      if (!selectedLease || !hasSelectedControl) {
        throw new Error('Observer mode · choose Take control before changing this Browser.');
      }
      await client.heartbeatBrowserSession(
        selected.id,
        'controller',
        browserClientId,
        selectedLease,
      );
      leaseRenewedAtRef.current.set(selected.id, Date.now());
      const response = await client.runBrowserActions(selected.id, selectedLease, [action]);
      if (!response.ok) throw new Error('Browser navigation failed.');
      const session = await client.getBrowserSession(selected.id);
      if (!mountedRef.current) return;
      setSessions((current) => current.map((item) => item.id === session.id ? session : item));
      if (session.url) setAddress(session.url);
    } catch (cause) {
      if (mountedRef.current) {
        setError(browserErrorMessage(cause, 'Browser navigation failed.'));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [browserClientId, client, hasSelectedControl, selected, selectedLease]);

  const toggleViewport = useCallback(() => {
    const mode = selected?.viewport_mode === 'desktop' ? 'mobile' : 'desktop';
    void runNavigationAction({ type: 'viewport', mode });
  }, [runNavigationAction, selected?.viewport_mode]);

  const [streamUrl, setStreamUrl] = useState<string | null>(null);
  useEffect(() => {
    setStreamUrl(null);
    const selectedStreamUrl = selected?.stream_url;
    if (!client || !selectedStreamUrl) return;
    const abort = new AbortController();
    const load = async () => {
      try {
        const url = client.browserStreamUrl(
          selectedStreamUrl,
          hasSelectedControl ? 'controller' : 'viewer',
          browserClientId,
          hasSelectedControl ? selectedLease ?? undefined : undefined,
        );
        const authorized = serverToken?.startsWith('mitsuro_device_')
          ? await authorizeDeviceStream(
              url,
              serverToken,
              abort.signal,
              platformFetch as typeof fetch | undefined,
            )
          : withBrowserStreamAuthQuery(url, serverToken);
        if (!abort.signal.aborted) setStreamUrl(authorized);
      } catch {
        if (!abort.signal.aborted) {
          setError('Stream authorization failed. Reopen the browser tab to retry.');
        }
      }
    };
    void load();
    return () => abort.abort();
  }, [
    browserClientId,
    client,
    controlRevision,
    hasSelectedControl,
    selected?.stream_url,
    selectedLease,
    serverToken,
  ]);

  const controlsReady = Boolean(selected && hasSelectedControl && !awaitingFreshLease);
  const showControlNotice = Boolean(
    selected &&
      isSessionRunnable(selected) &&
      !hasSelectedControl &&
      !bootstrapping &&
      !awaitingFreshLease &&
      claimingSessionId !== selected.id,
  );
  const canRenderStream = Boolean(
    selected && streamUrl && visible && !bootstrapping && !awaitingFreshLease,
  );
  const emptyState = resolveBrowserEmptyState({
    hasClient: Boolean(client),
    loaded,
    available,
    bootstrapping: bootstrapping || awaitingFreshLease || (busy && !selected),
    selectedError: selected?.last_error ?? null,
    error,
  });

  const handleRetry = useCallback(() => {
    if (!available) {
      autoOpenedRef.current = false;
      void refresh();
      return;
    }
    void navigateTo(address || defaultBrowserAddress(serverUrl, ports), true);
  }, [address, available, navigateTo, ports, refresh, serverUrl]);

  return (
    <View style={[styles.root, { backgroundColor: t.background }]}>
      <View style={[styles.tabBar, { borderColor: t.border }]}>
        <DraggableTabStrip>
          {sessions.map((session) => {
            const active = session.id === selected?.id;
            return (
              <View
                key={session.id}
                style={[
                  styles.tab,
                  { borderColor: active ? t.userMessage : t.border, backgroundColor: active ? t.card : 'transparent' },
                ]}
              >
                  <Pressable
                    accessibilityRole="tab"
                    accessibilityState={{ selected: active }}
                    accessibilityLabel={browserTabLabel(session)}
                    onPress={() => selectTab(session)}
                    style={styles.tabSelect}
                  >
                    <Text style={[styles.tabTitle, { color: active ? t.foreground : t.mutedForeground }]} numberOfLines={1}>
                      {browserTabLabel(session)}
                    </Text>
                  </Pressable>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={`Close ${browserTabLabel(session)} tab`}
                    hitSlop={6}
                    onPressIn={(event) => event.stopPropagation()}
                    onPress={(event) => {
                      event.stopPropagation();
                      void closeTab(session);
                    }}
                    style={styles.tabClose}
                  >
                    <X size={12} color={t.mutedForeground} strokeWidth={1.8} />
                  </Pressable>
                </View>
              );
            })}
          </DraggableTabStrip>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="New browser tab"
            onPress={() => void navigateTo(defaultBrowserAddress(serverUrl, ports), true)}
            disabled={busy || !client || !available}
            style={styles.tabAction}
          >
            <Plus size={16} color={client && available ? t.mutedForeground : t.border} strokeWidth={1.8} />
          </Pressable>
          {ports.length > 0 ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Live ports"
              accessibilityState={{ expanded: portsOpen }}
              onPress={() => setPortsOpen((open) => !open)}
              style={styles.portsToggle}
            >
              <View style={[styles.liveDot, { backgroundColor: t.pulse }]} />
              <ChevronDown size={12} color={t.mutedForeground} strokeWidth={2} />
            </Pressable>
          ) : null}
        </View>

      <View style={[styles.toolbar, { borderBottomColor: t.border }]}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Back"
          onPress={() => void runNavigationAction({ type: 'back' })}
          disabled={busy || !controlsReady}
          style={styles.iconButton}
        >
          <ArrowLeft size={15} color={controlsReady ? t.mutedForeground : t.border} strokeWidth={1.8} />
        </Pressable>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Reload"
          onPress={() => void runNavigationAction({ type: 'reload' })}
          disabled={busy || !controlsReady}
          style={styles.iconButton}
        >
          {busy ? (
            <ActivityIndicator size="small" color={t.pulse} />
          ) : (
            <RefreshCw size={14} color={controlsReady ? t.mutedForeground : t.border} strokeWidth={1.8} />
          )}
        </Pressable>
        <TextInput
          value={address}
          onFocus={() => {
            addressFocusedRef.current = true;
          }}
          onBlur={() => {
            addressFocusedRef.current = false;
          }}
          onChangeText={(next) => {
            addressEditedRef.current = true;
            setAddress(next);
          }}
          onSubmitEditing={() => void openAddress()}
          returnKeyType="go"
          autoCapitalize="none"
          autoCorrect={false}
          placeholder="URL or file.html"
          placeholderTextColor={t.mutedForeground}
          style={[styles.addressInput, { color: t.foreground, backgroundColor: t.card }]}
        />
        {Platform.OS !== 'web' ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Type into Browser page"
            onPress={() =>
              webViewRef.current?.injectJavaScript?.(
                'window.__mitsuroFocusKeyboard && window.__mitsuroFocusKeyboard(); true;',
              )
            }
            disabled={busy || !controlsReady}
            style={styles.iconButton}
          >
            <Keyboard
              size={15}
              color={controlsReady ? t.mutedForeground : t.border}
              strokeWidth={1.8}
            />
          </Pressable>
        ) : null}
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Switch to ${selected?.viewport_mode === 'desktop' ? 'mobile' : 'desktop'} viewport`}
          onPress={toggleViewport}
          disabled={busy || !controlsReady}
          style={styles.iconButton}
        >
          {selected?.viewport_mode === 'desktop' ? (
            <Smartphone size={15} color={controlsReady ? t.mutedForeground : t.border} strokeWidth={1.8} />
          ) : (
            <Monitor size={15} color={controlsReady ? t.mutedForeground : t.border} strokeWidth={1.8} />
          )}
        </Pressable>
      </View>

      {showControlNotice ? (
        <View style={[styles.controlNotice, { borderColor: t.border }]}>
          <Text style={[styles.controlNoticeText, { color: t.mutedForeground }]} numberOfLines={1}>
            {selected?.controller && selected.controller.client_id !== browserClientId
              ? 'Controlled elsewhere'
              : 'Observer mode'}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Take control of Browser"
            onPress={() => void takeSelectedControl()}
            disabled={busy}
            style={[styles.controlButton, { borderColor: t.pulse }]}
          >
            {busy ? (
              <ActivityIndicator size="small" color={t.pulse} />
            ) : (
              <Text style={[styles.controlButtonText, { color: t.foreground }]}>Take control</Text>
            )}
          </Pressable>
        </View>
      ) : null}

      {portsOpen ? (
        <View style={[styles.portDrawer, { borderColor: t.border, backgroundColor: t.surfaceElevated }]}>
          <Text style={[styles.drawerLabel, { color: t.mutedForeground }]}>Live ports</Text>
          {ports.map((port) => (
            <Pressable
              key={port.port}
              accessibilityRole="menuitem"
              accessibilityLabel={`Open ${port.name || `port ${port.port}`} in new tab`}
              onPress={() => openPort(port)}
              disabled={busy}
              style={styles.portRow}
            >
              <View style={[styles.liveDot, { backgroundColor: t.pulse }]} />
              <Text style={[styles.portName, { color: t.foreground }]} numberOfLines={1}>
                {port.name || `Port ${port.port}`}
              </Text>
              <Text style={{ color: t.mutedForeground }}>:{port.port}</Text>
            </Pressable>
          ))}
        </View>
      ) : null}

      <View style={[styles.viewport, { backgroundColor: t.background }]}>
        {canRenderStream && selected && streamUrl ? (
          <AtlasStream
            key={selected.id}
            streamUrl={streamUrl}
            interactive={hasSelectedControl}
            backgroundColor={t.background}
            mutedColor={t.mutedForeground}
            accentColor={t.pulse}
            serverUrl={serverUrl}
            webViewRef={webViewRef}
          />
        ) : (
          <View style={styles.empty}>
            {emptyState.kind === 'loading' ? (
              <ActivityIndicator size="small" color={t.pulse} />
            ) : null}
            <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
              {emptyState.message}
            </Text>
            {emptyState.canRetry ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={emptyState.actionLabel === 'Open Browser' ? 'Open Browser' : 'Retry Browser'}
                onPress={handleRetry}
                disabled={busy}
                style={[styles.retryButton, { borderColor: t.pulse, backgroundColor: `${t.pulse}18` }]}
              >
                <Text style={[styles.retryButtonText, { color: t.foreground }]}>
                  {emptyState.actionLabel ?? 'Retry'}
                </Text>
              </Pressable>
            ) : null}
          </View>
        )}
      </View>

      {error && selected && canRenderStream ? (
        <Text style={[styles.note, { color: t.destructive ?? '#ef4444' }]}>{error}</Text>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1, position: 'relative' },
  tabBar: {
    height: 38,
    borderBottomWidth: StyleSheet.hairlineWidth,
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 8,
  },
  tabScroller: { flex: 1, minWidth: 0 },
  tabs: { alignItems: 'center', gap: 5, paddingRight: 5 },
  tab: {
    height: 28,
    minWidth: 88,
    maxWidth: 164,
    flexDirection: 'row',
    alignItems: 'stretch',
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 8,
    overflow: 'hidden',
  },
  tabSelect: {
    flex: 1,
    minWidth: 0,
    flexDirection: 'row',
    alignItems: 'center',
    paddingLeft: 10,
  },
  tabClose: { width: 26, alignItems: 'center', justifyContent: 'center' },
  tabTitle: { flex: 1, fontSize: 12, fontWeight: '500' },
  tabAction: {
    width: 32,
    height: 32,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
  },
  portsToggle: {
    height: 32,
    paddingHorizontal: 6,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 3,
  },
  toolbar: {
    height: 44,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 2,
    paddingHorizontal: 6,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: colors.glass.border,
  },
  controlNotice: {
    minHeight: 36,
    borderBottomWidth: StyleSheet.hairlineWidth,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    paddingHorizontal: 10,
  },
  controlNoticeText: { flex: 1, minWidth: 0, fontSize: 11 },
  controlButton: {
    minWidth: 92,
    height: 26,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    alignItems: 'center',
    justifyContent: 'center',
    paddingHorizontal: 10,
  },
  controlButtonText: { fontSize: 11, fontWeight: '600' },
  addressInput: {
    flex: 1,
    minWidth: 60,
    height: 34,
    borderRadius: 8,
    paddingHorizontal: 10,
    fontSize: 12,
  },
  iconButton: {
    width: 32,
    height: 34,
    alignItems: 'center',
    justifyContent: 'center',
    borderRadius: 8,
  },
  portDrawer: {
    position: 'absolute',
    zIndex: 20,
    top: 38,
    right: 8,
    width: 226,
    backgroundColor: colors.surfaceElevated,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    paddingVertical: 6,
    shadowColor: '#000',
    shadowOpacity: 0.28,
    shadowRadius: 18,
    shadowOffset: { width: 0, height: 8 },
    elevation: 12,
  },
  drawerLabel: {
    paddingHorizontal: 10,
    paddingVertical: 5,
    fontSize: 10,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.7,
  },
  portRow: {
    minHeight: 38,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingHorizontal: 10,
  },
  liveDot: { width: 6, height: 6, borderRadius: 3 },
  portName: { flex: 1, fontSize: 13 },
  viewport: { flex: 1, backgroundColor: colors.background },
  webview: { flex: 1, backgroundColor: colors.background },
  empty: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 24, gap: 12 },
  emptyText: { fontSize: 13, lineHeight: 19, textAlign: 'center' },
  retryButton: {
    minHeight: 34,
    paddingHorizontal: 16,
    borderRadius: 9,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: 'center',
    justifyContent: 'center',
  },
  retryButtonText: { fontSize: 13, fontWeight: '600' },
  note: { fontSize: 12, lineHeight: 17, paddingHorizontal: 10, paddingBottom: 8 },
});
