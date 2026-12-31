import { open, save } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState, type FormEvent } from 'react';

interface Installation {
  id: string;
  name: string;
  addonsPath: string;
  lastScannedAt: string | null;
}

interface AddonFolder {
  id: string;
  relativePath: string;
  status: 'adopted' | 'unmanaged' | 'missing';
  modules: TocModule[];
  newSincePreviousScan: boolean;
}

interface TocModule {
  relativePath: string;
  title: string | null;
  author: string | null;
  version: string | null;
  interfaceName: string | null;
  notes: string | null;
  warnings: string[];
}

interface ManagedPackage {
  id: string;
  installationId: string;
  name: string;
  enabled: boolean;
  sourceName: string | null;
  folders: string[];
  backupPath: string | null;
}

interface AddonOperation {
  id: string;
  installationId: string;
  packageId: string | null;
  operationType: string;
  status: string;
  summary: string;
  backupPath: string | null;
  startedAt: string;
  completedAt: string | null;
}

type InstallationNameForm =
  | { mode: 'add'; addonsPath: string }
  | { mode: 'rename'; installationId: string };

export default function App() {
  const [installations, setInstallations] = useState<Installation[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [addons, setAddons] = useState<AddonFolder[]>([]);
  const [packages, setPackages] = useState<ManagedPackage[]>([]);
  const [operations, setOperations] = useState<AddonOperation[]>([]);
  const [activityView, setActivityView] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [layout, setLayout] = useState<'grid' | 'list'>('grid');
  const [addonSearch, setAddonSearch] = useState('');
  const [nameForm, setNameForm] = useState<InstallationNameForm | null>(null);
  const [installationName, setInstallationName] = useState('');
  const [nameError, setNameError] = useState<{ message: string; invalidName: boolean } | null>(null);
  const [savingName, setSavingName] = useState(false);
  const addButtonRef = useRef<HTMLButtonElement>(null);
  const renameButtonRef = useRef<HTMLButtonElement>(null);
  const nameInputRef = useRef<HTMLInputElement>(null);
  const focusAfterClose = useRef<InstallationNameForm['mode'] | null>(null);
  const searchTerm = addonSearch.trim().toLowerCase();
  const filteredAddons = addons.filter((addon) => {
    if (!searchTerm) return true;
    return [
      addon.relativePath,
      ...addon.modules.flatMap((module) => [
        module.title,
        module.author,
        module.version,
        module.interfaceName,
        module.notes,
        module.relativePath,
      ]),
    ].some((value) => value?.toLowerCase().includes(searchTerm));
  });

  useEffect(() => {
    if (nameForm) {
      nameInputRef.current?.focus();
    } else if (focusAfterClose.current) {
      (focusAfterClose.current === 'add' ? addButtonRef : renameButtonRef).current?.focus();
      focusAfterClose.current = null;
    }
  }, [nameForm]);

  useEffect(() => {
    if (nameError && !savingName) nameInputRef.current?.focus();
  }, [nameError, savingName]);

  async function refresh() {
    const items = await invoke<Installation[]>('list_installations');
    setInstallations(items);
    if (!selectedId && items.length > 0) setSelectedId(items[0].id);
  }

  async function rescan() {
    if (!selectedId) return;
    try {
      setError(null);
      await invoke('scan_installation', { installationId: selectedId });
      setAddons(await invoke<AddonFolder[]>('list_addons', { installationId: selectedId }));
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function refreshManagement() {
    if (!selectedId) {
      setPackages([]);
      setOperations([]);
      return;
    }
    const nextPackages = await invoke<ManagedPackage[]>('list_managed_packages', { installationId: selectedId });
    const nextOperations = await invoke<AddonOperation[]>('list_addon_operations', { installationId: selectedId });
    setPackages(Array.isArray(nextPackages) ? nextPackages : []);
    setOperations(Array.isArray(nextOperations) ? nextOperations : []);
  }

  async function installLocalZip() {
    if (!selectedId) return;
    try {
      setError(null);
      const selected = await open({
        multiple: false,
        title: 'Select add-on ZIP',
        filters: [{ name: 'ZIP archives', extensions: ['zip'] }],
      });
      if (typeof selected !== 'string') return;
      await invoke('install_local_zip', { installationId: selectedId, archivePath: selected });
      await rescan();
      await refreshManagement();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function setPackageEnabled(packageId: string, enabled: boolean) {
    try {
      setError(null);
      await invoke('set_local_package_enabled', { packageId, enabled });
      await rescan();
      await refreshManagement();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function removePackage(managedPackage: ManagedPackage) {
    if (!window.confirm(`Remove "${managedPackage.name}" and keep a rollback backup?`)) return;
    try {
      setError(null);
      await invoke('remove_local_package', { packageId: managedPackage.id });
      await rescan();
      await refreshManagement();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function rollbackOperation(operationId: string) {
    if (!window.confirm('Restore the backup for this operation?')) return;
    try {
      setError(null);
      await invoke('rollback_addon_operation', { operationId });
      await rescan();
      await refreshManagement();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function chooseFolder() {
    try {
      setError(null);
      const selected = await open({ directory: true, multiple: false, title: 'Select WoW AddOns directory' });
      if (typeof selected !== 'string') return;
      setInstallationName('');
      setNameError(null);
      setNameForm({ mode: 'add', addonsPath: selected });
    } catch (cause) {
      setError(String(cause));
    }
  }

  function startRename() {
    const installation = installations.find((item) => item.id === selectedId);
    if (!installation) return;
    setError(null);
    setInstallationName(installation.name);
    setNameError(null);
    setNameForm({ mode: 'rename', installationId: installation.id });
  }

  function closeNameForm(mode: InstallationNameForm['mode']) {
    focusAfterClose.current = mode;
    setNameForm(null);
    setNameError(null);
  }

  async function saveInstallationName(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!nameForm || savingName) return;
    const name = installationName.trim();
    if (!name) {
      setNameError({ message: 'Enter an installation name.', invalidName: true });
      nameInputRef.current?.focus();
      return;
    }

    setNameError(null);
    setSavingName(true);
    let installationAdded = false;
    try {
      if (nameForm.mode === 'rename') {
        await invoke('rename_installation', { installationId: nameForm.installationId, name });
        setInstallations((items) => items.map((item) =>
          item.id === nameForm.installationId ? { ...item, name } : item,
        ));
        closeNameForm('rename');
      } else {
        const installation = await invoke<Installation>('add_installation', {
          name,
          addonsPath: nameForm.addonsPath,
        });
        installationAdded = true;
        const alreadyAdded = installations.some((item) => item.id === installation.id);
        setInstallations((items) =>
          items.some((item) => item.id === installation.id) ? items : [...items, installation],
        );
        setSelectedId(installation.id);
        closeNameForm('add');
        if (alreadyAdded) {
          setError(`This folder is already added as "${installation.name}". Use Rename to change its name.`);
        }
        await invoke('scan_installation', { installationId: installation.id });
        setAddons(await invoke<AddonFolder[]>('list_addons', { installationId: installation.id }));
      }
    } catch (cause) {
      if (installationAdded) {
        setError(String(cause));
      } else {
        setNameError({ message: String(cause), invalidName: false });
      }
    } finally {
      setSavingName(false);
    }
  }

  async function adoptAddon(folderId: string) {
    try {
      setError(null);
      await invoke('adopt_addon', { folderId });
      if (selectedId) {
        setAddons(await invoke<AddonFolder[]>('list_addons', { installationId: selectedId }));
      }
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function exportDiagnostics() {
    const destination = await save({
      title: 'Export diagnostic bundle',
      defaultPath: 'wow-addon-manager-diagnostics.json',
      filters: [{ name: 'JSON', extensions: ['json'] }],
    });
    if (typeof destination !== 'string') return;
    try {
      setError(null);
      await invoke('export_diagnostics', { destinationPath: destination });
    } catch (cause) {
      setError(String(cause));
    }
  }

  useEffect(() => {
    refresh().catch((cause) => setError(String(cause)));
  }, []);

  useEffect(() => {
    if (!selectedId) {
      setAddons([]);
      setPackages([]);
      setOperations([]);
      return;
    }
    invoke<AddonFolder[]>('list_addons', { installationId: selectedId })
      .then(setAddons)
      .catch((cause) => setError(String(cause)));
    invoke<ManagedPackage[]>('list_managed_packages', { installationId: selectedId })
      .then((items) => setPackages(Array.isArray(items) ? items : []))
      .catch((cause) => setError(String(cause)));
    invoke<AddonOperation[]>('list_addon_operations', { installationId: selectedId })
      .then((items) => setOperations(Array.isArray(items) ? items : []))
      .catch((cause) => setError(String(cause)));
  }, [selectedId]);

  return (
    <main className="app-shell">
      <aside className="sidebar">
        <div className="brand">WAM</div>
        <nav aria-label="Primary navigation">
          <button className={`nav-item${activityView ? '' : ' active'}`} onClick={() => setActivityView(false)}>My Add-ons</button>
          <button className="nav-item" disabled>Discover</button>
          <button className="nav-item" disabled>Profiles</button>
          <button className={`nav-item${activityView ? ' active' : ''}`} onClick={() => setActivityView(true)}>Activity</button>
        </nav>
        <button ref={addButtonRef} className="secondary-button" onClick={chooseFolder} disabled={!!nameForm}>Add installation</button>
      </aside>
      <section className="content">
        <header className="topbar">
          <label>
            Installation
            <select value={selectedId ?? ''} onChange={(event) => setSelectedId(event.target.value)} disabled={!!nameForm}>
              {installations.map((item) => (
                <option key={item.id} value={item.id}>{item.name}</option>
              ))}
            </select>
          </label>
          <div className="topbar-actions">
            <button ref={renameButtonRef} className="secondary-button" onClick={startRename} disabled={!selectedId || !!nameForm}>Rename</button>
            <button className="secondary-button" onClick={exportDiagnostics}>Export diagnostics</button>
            <button className="secondary-button" onClick={installLocalZip} disabled={!selectedId}>Install ZIP</button>
            <button className="primary-button" onClick={rescan} disabled={!selectedId}>Rescan</button>
          </div>
        </header>
        {error && <div className="error-banner" role="alert">{error}</div>}
        {nameForm && (
          <form className="installation-name-form" onSubmit={saveInstallationName} noValidate>
            <div className="installation-name-field">
              <label htmlFor="installation-name">{nameForm.mode === 'add' ? 'Name new installation' : 'Rename installation'}</label>
              <input
                ref={nameInputRef}
                id="installation-name"
                value={installationName}
                onChange={(event) => { setInstallationName(event.target.value); setNameError(null); }}
                aria-invalid={nameError?.invalidName || undefined}
                aria-describedby={nameError ? 'installation-name-error' : undefined}
                required
                disabled={savingName}
              />
              {nameError && <span id="installation-name-error" className="name-error" role="alert">{nameError.message}</span>}
            </div>
            <div className="installation-name-actions">
              <button type="submit" className="primary-button" disabled={savingName}>Save</button>
              <button type="button" className="secondary-button" onClick={() => closeNameForm(nameForm.mode)} disabled={savingName}>Cancel</button>
            </div>
          </form>
        )}
        {activityView ? (
          <section className="activity-panel" aria-label="Activity history">
            <h1>Activity</h1>
            {operations.map((operation) => (
              <article className="operation-row" key={operation.id}>
                <div>
                  <strong>{operation.operationType}</strong>
                  <span className={`operation-status status-${operation.status.toLowerCase()}`}>{operation.status}</span>
                  <p>{operation.summary}</p>
                  <time>{operation.startedAt}</time>
                </div>
                {operation.backupPath && operation.status !== 'Failed' && (
                  <button className="secondary-button" onClick={() => rollbackOperation(operation.id)}>Rollback</button>
                )}
              </article>
            ))}
            {operations.length === 0 && <div className="empty-state">No local operations recorded.</div>}
          </section>
        ) : (
        <>
        {packages.length > 0 && (
          <section className="managed-packages" aria-label="Managed add-ons">
            {packages.map((addon) => (
              <article className="managed-package" key={addon.id}>
                <div>
                  <strong>{addon.name}</strong>
                  <span>{addon.enabled ? 'Enabled' : 'Disabled'}</span>
                  <small>{addon.folders.join(', ')}</small>
                </div>
                <button className="secondary-button" onClick={() => setPackageEnabled(addon.id, !addon.enabled)}>
                  {addon.enabled ? 'Disable' : 'Enable'}
                </button>
                <button className="secondary-button" onClick={() => removePackage(addon)}>Remove</button>
              </article>
            ))}
          </section>
        )}
        <div className="layout-toolbar">
          <input
            className="addon-search"
            type="search"
            aria-label="Search installed add-ons"
            placeholder="Search add-ons"
            value={addonSearch}
            onChange={(event) => setAddonSearch(event.target.value)}
          />
          <div className="layout-toggle" role="group" aria-label="Add-on layout">
            <button type="button" aria-pressed={layout === 'grid'} onClick={() => setLayout('grid')}>Grid</button>
            <button type="button" aria-pressed={layout === 'list'} onClick={() => setLayout('list')}>List</button>
          </div>
        </div>
        <div className={`addon-grid${layout === 'list' ? ' addon-list' : ''}`} role="region" aria-label="Add-ons" tabIndex={0}>
          {filteredAddons.map((addon) => (
            <article className="addon-card" key={addon.id}>
              <div className="addon-info">
                <div className="addon-heading">
                  <h2>{addon.modules[0]?.title ?? addon.relativePath}</h2>
                  <span className={`status status-${addon.status.toLowerCase()}`}>{addon.status}</span>
                </div>
                {addon.newSincePreviousScan && <span className="new-state">New</span>}
                <p className="folder-name">{addon.relativePath}</p>
              </div>
              {addon.status === 'unmanaged' && (
                <button className="secondary-button adopt-button" onClick={() => adoptAddon(addon.id)}>
                  Adopt add-on
                </button>
              )}
              <div className="addon-modules">
                {addon.modules.map((module) => (
                  <div className="module" key={module.relativePath}>
                    <span>{module.relativePath}</span>
                    {module.version && <span>v{module.version}</span>}
                    {module.warnings.length > 0 && <span className="warning">Warnings: {module.warnings.length}</span>}
                  </div>
                ))}
              </div>
            </article>
          ))}
          {selectedId && addons.length === 0 && (
            <div className="empty-state">No add-ons found in the selected AddOns directory.</div>
          )}
          {addons.length > 0 && filteredAddons.length === 0 && (
            <div className="empty-state">No add-ons match your search.</div>
          )}
        </div>
        </>
        )}
      </section>
    </main>
  );
}
