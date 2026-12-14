export type PluginHostErrorCode = "plugin.permission_expired"|"plugin.permission_denied"|"plugin.permission_required"|"plugin.context_changed"|"plugin.timeout"|"plugin.cancelled"|"plugin.conflict"|"plugin.limit_exceeded"|"plugin.unavailable"|"plugin.invalid_request"|"plugin.internal"|"plugin.disposed";
export interface PluginHostErrorDTO {code:PluginHostErrorCode;message:string;retryable:boolean;outcomeUnknown:boolean;requestId:string|null}
const codes=new Set<PluginHostErrorCode>(["plugin.permission_expired","plugin.permission_denied","plugin.permission_required","plugin.context_changed","plugin.timeout","plugin.cancelled","plugin.conflict","plugin.limit_exceeded","plugin.unavailable","plugin.invalid_request","plugin.internal","plugin.disposed"]);
const identifier=(value:unknown):string|null=>typeof value==='string'&&value.length<=256&&/^[A-Za-z0-9:_-]+$/.test(value)?value:null;
/** Only structured native errors are trusted. Legacy strings and UI exceptions
 * may contain credentials, tool arguments or private paths and are never echoed. */
export function toPluginHostError(reason:unknown,requestId:unknown,mayHaveExecuted=false):PluginHostErrorDTO {
 if(reason&&typeof reason==='object'){
  const error=reason as Partial<PluginHostErrorDTO>;
  if(codes.has(error.code as PluginHostErrorCode)&&typeof error.message==='string'&&typeof error.retryable==='boolean'&&typeof error.outcomeUnknown==='boolean'){
   return {code:error.code as PluginHostErrorCode,message:error.message.slice(0,1000),retryable:error.retryable&&!error.outcomeUnknown,outcomeUnknown:error.outcomeUnknown,requestId:identifier(error.requestId)||identifier(requestId)};
  }
 }
 return {code:'plugin.internal',message:mayHaveExecuted?'The operation outcome is unknown. Inspect task status and affected state; do not automatically retry.':'The host request failed. Check plugin diagnostics for its request identifier.',retryable:false,outcomeUnknown:mayHaveExecuted,requestId:identifier(requestId)};
}

/** Shared trusted UI wrapper, preserving the wire fields for bridge forwarding. */
export class PluginHostError extends Error implements PluginHostErrorDTO {
 readonly code:PluginHostErrorCode;readonly retryable:boolean;readonly outcomeUnknown:boolean;readonly requestId:string|null;
 constructor(error:PluginHostErrorDTO){super(error.message);this.name='HostError';this.code=error.code;this.retryable=error.retryable&&!error.outcomeUnknown;this.outcomeUnknown=error.outcomeUnknown;this.requestId=error.requestId;}
}
