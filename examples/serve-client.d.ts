export interface HelloResponse {
  type: 'hello';
  id: number;
  protocol: number;
  version: string;
  capabilities: string[];
}

export interface MoteEvent {
  type: 'event';
  event: 'text_delta' | 'tool_call' | 'tool_progress' | 'tool_result' | string;
  session: string;
  id: number;
  text?: string;
  name?: string;
  arguments?: unknown;
}

export interface DoneResponse {
  type: 'done';
  session: string;
  id: number;
  text: string;
}

export interface SessionDetail {
  id: string;
  title?: string | null;
  updated_at: number;
  message_count: number;
}

export interface SessionsResponse {
  type: 'sessions';
  id: number;
  sessions: string[];
  details: SessionDetail[];
}

export interface ExportResponse {
  type: 'export';
  id: number;
  session: string;
  title?: string | null;
  updated_at?: number;
  message_count: number;
  messages: unknown[];
}

export interface CancelledResponse {
  type: 'cancelled';
  id: number;
  target?: unknown;
  session?: string;
  count: number;
}

export interface ClientOptions {
  exe?: string;
  cwd?: string;
  env?: Record<string, string>;
}

export interface SendOptions {
  onEvent?: (event: MoteEvent) => void;
  signal?: AbortSignal;
}

export class MoteClient {
  constructor(options?: ClientOptions);
  hello(): Promise<HelloResponse>;
  listSessions(): Promise<SessionsResponse>;
  listTools(): Promise<{ type: 'tools'; id: number; tools: string[] }>;
  inspect(session: string, prompt?: string): Promise<unknown>;
  send(session: string, text: string, options?: SendOptions): Promise<DoneResponse>;
  cancel(filters?: { target?: number; session?: string }): Promise<CancelledResponse>;
  rename(session: string, options: { title?: string; newSession?: string }): Promise<unknown>;
  deleteSession(session: string): Promise<unknown>;
  exportSession(session: string): Promise<ExportResponse>;
  mount(dir: string): Promise<unknown>;
  unmount(dir: string): Promise<unknown>;
  reload(): Promise<unknown>;
  close(): Promise<void>;
}
