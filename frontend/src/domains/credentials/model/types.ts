import type { Readable, Writable } from "svelte/store";

export type CredentialStatusTone = "error" | "info" | "success";
export type CredentialTranslate = (key: string, fallback?: string) => string;
export type CredentialAuthType =
  "agent" | "password" | "private_key" | "private_key_file";

export interface CredentialApiRow {
  auth_type: CredentialAuthType;
  connection_count: number;
  enable_enabled: boolean;
  has_auth_secret: boolean;
  has_enable_password: boolean;
  has_passphrase: boolean;
  has_password: boolean;
  id: string;
  name: string;
  private_key_path: string | null;
  referencing_connections: string[];
  username: string;
}

export interface CredentialDetail extends CredentialApiRow {
  etag?: string;
}

export interface CredentialRow {
  authType: CredentialAuthType;
  connectionCount: number;
  enableEnabled: boolean;
  hasAuthSecret: boolean;
  hasEnablePassword: boolean;
  hasPassphrase: boolean;
  hasPassword: boolean;
  id: string;
  name: string;
  privateKeyPath: string;
  referencingConnections: string[];
  searchText: string;
  username: string;
}

export interface CredentialForm {
  authType: CredentialAuthType;
  connectionCount: number;
  enableEnabled: boolean;
  enablePassword: string;
  hasAuthSecret: boolean;
  hasEnablePassword: boolean;
  hasPassphrase: boolean;
  hasPassword: boolean;
  name: string;
  passphrase: string;
  password: string;
  privateKey: string;
  privateKeyPath: string;
  referencingConnections: string[];
  username: string;
}

export interface CredentialSavePayload {
  auth_type: CredentialAuthType;
  enable_enabled: boolean;
  enable_password: string | null;
  name: string;
  passphrase: string | null;
  password: string | null;
  private_key: string | null;
  private_key_path: string | null;
  username: string;
}

export interface CredentialImportFailure {
  message: string;
  name: string;
  row: number;
}

export interface CredentialImportReport {
  created: number;
  failed: number;
  failures: CredentialImportFailure[];
  fileName: string;
  imported: number;
  totalRows: number;
  updated: number;
}

export interface CredentialImportApiReport {
  created: number;
  failed: number;
  failures: Array<{ message: string; name: string | null; row: number }>;
  file_name: string;
  imported: number;
  total_rows: number;
  updated: number;
}

export interface CredentialStatus {
  text: string;
  tone: CredentialStatusTone;
}

export interface CredentialsPageState {
  credentials: CredentialRow[];
  deleteTarget: CredentialRow | null;
  deleting: boolean;
  form: CredentialForm;
  loaded: boolean;
  loading: boolean;
  saving: boolean;
  searchQuery: string;
  selectedId: string;
  status: CredentialStatus;
}

export interface CredentialsPageDisplay extends CredentialsPageState {
  filteredCredentials: CredentialRow[];
}

export interface CredentialCreateState {
  error: string;
  form: CredentialForm;
  open: boolean;
  saving: boolean;
}

export interface CredentialImportState {
  error: string;
  file: File | null;
  importing: boolean;
  open: boolean;
  report: CredentialImportReport | null;
  templateLoading: boolean;
  templateStatus: string;
}

export interface CredentialOption {
  optionLabel: string;
  optionValue: string;
}

export interface CredentialOptionsState {
  credentials: CredentialRow[];
  error: string;
  loading: boolean;
}

export interface CredentialOptionsDisplay extends CredentialOptionsState {
  credentialOptionRows: CredentialOption[];
}

export interface CredentialBlobPayload {
  blob: Blob;
  filename: string;
}

export interface CredentialDeleteResponse {
  deleted: boolean;
}

export interface CredentialsApi {
  createCredential(payload: CredentialSavePayload): Promise<CredentialApiRow>;
  deleteCredential(
    id: string,
    etag?: string,
  ): Promise<CredentialDeleteResponse>;
  downloadImportTemplate(language: string): Promise<CredentialBlobPayload>;
  getCredential(id: string): Promise<CredentialDetail>;
  importCredentials(file: File): Promise<CredentialImportApiReport>;
  listCredentials(): Promise<CredentialApiRow[]>;
  updateCredential(
    id: string,
    payload: CredentialSavePayload,
    etag?: string,
  ): Promise<CredentialApiRow>;
}

export interface CredentialsRuntime {
  download(blob: Blob, filename: string): void;
}

export interface CredentialsWorkspaceOptions {
  api?: Partial<CredentialsApi>;
}

export interface CredentialCreateWorkspaceOptions extends CredentialsWorkspaceOptions {
  onCreated?: (row: CredentialRow) => void | Promise<void>;
}

export interface CredentialImportWorkspaceOptions extends CredentialsWorkspaceOptions {
  onImported?: (report: CredentialImportReport) => void | Promise<void>;
  runtime?: Partial<CredentialsRuntime>;
}

export interface CredentialsPageWorkspace {
  cancelRemove(): void;
  displayStateStore: Readable<CredentialsPageDisplay>;
  handleImported(report: CredentialImportReport): Promise<void>;
  loadCredentials(selectId?: string): Promise<void>;
  patchForm(patch: Partial<CredentialForm>): void;
  remove(): Promise<void>;
  requestRemove(): void;
  resetForm(): void;
  save(): Promise<void>;
  selectCredential(id: string): Promise<void>;
  setEnableEnabled(checked: boolean): void;
  setPageContext(context: { active: boolean }): Promise<void>;
  setSearchQuery(searchQuery: string): void;
  stateStore: Writable<CredentialsPageState>;
}

export interface CredentialCreateWorkspace {
  patchForm(patch: Partial<CredentialForm>): void;
  setEnableEnabled(checked: boolean): void;
  setOpen(open: boolean): void;
  stateStore: Writable<CredentialCreateState>;
  submit(): Promise<void>;
}

export interface CredentialImportWorkspace {
  downloadTemplate(language: string): Promise<void>;
  selectFile(file: File | null): void;
  setOpen(open: boolean): void;
  stateStore: Writable<CredentialImportState>;
  submitImport(): Promise<void>;
}

export interface CredentialOptionsWorkspace {
  displayStateStore: Readable<CredentialOptionsDisplay>;
  handleCreated(row: CredentialRow): void;
  loadOptions(): Promise<void>;
  stateStore: Writable<CredentialOptionsState>;
}
