// What Network -> Diagnostics reads and runs (see ARCHITECTURE.md).
import { type UseMutationResult, useMutation } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import {
  type ArpScanRequest,
  type CommandResult,
  type DiagnosticNeighbour,
  type DiagnosticsContext,
  getDiagnosticNeighbours,
  loadDiagnosticsContext,
  type NslookupRequest,
  type PingRequest,
  runArpScan,
  runNslookup,
  runPing,
  runTraceroute,
  type TracerouteRequest,
} from './api';

export const diagnosticsQueries = {
  /** Capabilities, LuCI defaults, interfaces and device names for quick targets. */
  context: (): RouterQuery<DiagnosticsContext> => settingsQuery(['diagnostics', 'context'], loadDiagnosticsContext),
  /** Live IPv4 ARP and IPv6 NDP kernel neighbour table, read only while its tab is active. */
  neighbours: (): LiveQuery<DiagnosticNeighbour[]> => liveQuery(['diagnostics', 'neighbours'], getDiagnosticNeighbours, 10_000),
};

export function usePing(): UseMutationResult<CommandResult, Error, PingRequest> {
  return useMutation({ mutationFn: runPing });
}

export function useTraceroute(): UseMutationResult<CommandResult, Error, TracerouteRequest> {
  return useMutation({ mutationFn: runTraceroute });
}

export function useNslookup(): UseMutationResult<CommandResult, Error, NslookupRequest> {
  return useMutation({ mutationFn: runNslookup });
}

export function useArpScan(): UseMutationResult<CommandResult, Error, ArpScanRequest> {
  return useMutation({ mutationFn: runArpScan });
}
