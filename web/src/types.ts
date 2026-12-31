export interface SystemMetrics {
  sampled_at_unix_ms: number; platform: string; architecture: string; scope: string; uptime_seconds: number; cpu_count: number;
  cpu_percent: number | null; memory_total_bytes: number | null; memory_used_bytes: number | null; memory_available_bytes: number | null;
  swap_total_bytes: number | null; swap_used_bytes: number | null; load_average: number[]; disks_sampled_at_unix_ms: number;
  disks: { name: string; mount_point: string; total_bytes: number | null; available_bytes: number | null;
    read_bytes_per_second: number | null; written_bytes_per_second: number | null }[];
  networks: { name: string; received_bytes_per_second: number | null; transmitted_bytes_per_second: number | null }[];
}
export interface ProcessMetrics {
  pid: number; parent_pid: number | null; start_time_unix_seconds: number; name: string; command_hint?: string;
  exe_path?: string; cwd?: string; status: string;
  cpu_percent: number | null; rss_bytes: number; virtual_memory_bytes: number; user_id: string | null;
}
export interface ProcessList {
  sampled_at_unix_ms: number; total_visible: number; cached_count: number; cache_truncated: boolean; matched_count: number;
  limit: number; offset: number; sort: string; processes: ProcessMetrics[];
}
export interface ThreadMetrics {
  tid: number; start_time_ticks: number; name: string; status: string; cpu_percent: number | null;
}
export type ProcessThreads =
  | { status: 'available'; threads: ThreadMetrics[]; cache_truncated: boolean }
  | { status: 'unavailable' }
  | { status: 'unsupported' }
export interface ProcessDetail {
  sampled_at_unix_ms: number; process: ProcessMetrics; threads: ProcessThreads;
}
export interface StreamData { system: SystemMetrics; processes: ProcessList }
export interface SessionData { csrf_token: string; authenticated: boolean; expires_in_seconds: number }
export interface AuditQuery {
  from: number
  to: number
  limit?: number
  cursor?: number
  operation?: string
  outcome?: string
}
export interface AuditItem { sequence: number; at_unix_ms: number; operation: string; outcome: string; path: string; destination?: string | null; actor: string }
export interface AuditResult { from_unix_ms: number; to_unix_ms: number; limit: number; next_cursor: number | null; items: AuditItem[] }
export interface Health { status: string; version: string; sampled_at_unix_ms?: number | null; sample_age_ms?: number | null }
export interface UpdateStatus { current_version: string; latest_version: string; update_available: boolean; instructions: string }
export interface Sample {
  time: number; cpu: number | null; memory: number | null;
  swap: number | null; processCount: number | null; processTime: number;
  networks: SystemMetrics['networks']; disks: SystemMetrics['disks']; disksTime: number;
}
export interface MetricSummary { average: number | null; peak: number | null; samples: number }
export type HistoryObject = 'system' | 'network' | 'disk' | 'process'
export type HistoryResolution = 'auto' | '10s' | '30s' | '1m' | '5m' | '1h'
export interface NetworkHistory {
  id: string; name: string; received_bytes_per_second: MetricSummary; transmitted_bytes_per_second: MetricSummary;
}
export interface DiskHistory {
  id: string; name: string; mount_point: string; read_bytes_per_second: MetricSummary; written_bytes_per_second: MetricSummary;
}
export type HistoryMetric = 'cpu_percent' | 'memory_percent' | 'swap_percent' | 'load' | 'process_count'
  | 'network_received' | 'network_transmitted' | 'disk_read' | 'disk_written'
  | 'process_cpu_percent' | 'process_rss_bytes'
export interface HistoryPoint {
  from_unix_ms: number; to_unix_ms: number; samples: number;
  cpu_percent: MetricSummary; memory_percent: MetricSummary; swap_percent: MetricSummary;
  memory_used_bytes: MetricSummary; memory_total_bytes: MetricSummary;
  swap_used_bytes: MetricSummary; swap_total_bytes: MetricSummary;
  load_average: MetricSummary[];
  process_count: MetricSummary; networks: NetworkHistory[]; disks: DiskHistory[];
  networks_truncated: boolean; disks_truncated: boolean;
}
export interface HistoryResult {
  object?: Exclude<HistoryObject, 'process'>;
  from_unix_ms: number; to_unix_ms: number; resolution_ms: number; bucket_width_ms: number;
  retention_days: number; sample_interval_ms: number; dropped_samples: number; points: HistoryPoint[];
}
export interface ProcessHistoryRecord {
  bucket_unix_ms: number; sampled_at_unix_ms: number; process: ProcessMetrics;
}
export interface ProcessHistoryResult {
  resolution_ms: number; bucket_width_ms: number; from_unix_ms: number; to_unix_ms: number;
  sample_interval_ms: number; top_n: number; retention_days: number; dropped_samples: number;
  records: ProcessHistoryRecord[];
}
