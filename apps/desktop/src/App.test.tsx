// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';

const invoke = vi.hoisted(() => vi.fn());
const open = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open, save: vi.fn() }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('add-on layout', () => {
  let container: HTMLDivElement;
  let root: Root;

  function button(label: string): HTMLButtonElement {
    const result = Array.from(container.querySelectorAll('button'))
      .find((element) => element.textContent === label);
    if (!result) throw new Error(`Button not found: ${label}`);
    return result;
  }

  beforeEach(async () => {
    invoke.mockReset();
    open.mockReset();
    vi.stubGlobal('confirm', vi.fn());
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') {
        return Promise.resolve([{ id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null }]);
      }
      if (command === 'list_addons') {
        return Promise.resolve([{
          id: 'addon', relativePath: 'Example', status: 'unmanaged', newSincePreviousScan: true,
          modules: [{ relativePath: 'Example.toc', title: 'Example add-on', version: '1.0', warnings: [] }],
        }]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    invoke.mockClear();
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
  });

  it('checks updates on launch and places newer matched releases first in both layouts', async () => {
    let finishScan: (() => void) | undefined;
    let checked = false;
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
      ]);
      if (command === 'scan_installation') return new Promise<void>((resolve) => {
        finishScan = () => { checked = true; resolve(); };
      });
      if (command === 'list_addons') return Promise.resolve([
        ['A Current', 'github', 'owner/current', [2, 0, 0, 0], 'adopted'],
        ['B Github', 'github', 'owner/github', [1, 9, 0, 0], 'unmanaged'],
        ['C Missing', 'github', 'owner/missing', [1, 0, 0, 0], 'missing'],
        ['D CurseForge', 'curseforge', '42', [1, 9, 0, 0], 'adopted'],
      ].map(([name, provider, projectId, version, status]) => ({
        id: name, relativePath: name, status, modules: [{ relativePath: 'addon.toc', version: '1.9', warnings: [] }],
        [provider === 'github' ? 'githubUpdate' : 'curseforgeUpdate']: { projectId, version },
        providerRef: {
          provider, projectId, latestVersion: 'Version 2', latestReleaseVersion: checked ? [2, 0, 0, 0] : null,
          lastCheckedAt: null, lastError: null,
        },
      })));
      if (command === 'list_remote_releases') return Promise.resolve([{
        id: '34', displayName: '2.0', fileName: 'example.zip', releaseType: 'release',
        gameVersions: [], available: true, curseforgeVersion: [2, 0, 0, 0],
        updateAssets: [{ id: '34', name: 'example.zip' }],
      }]);
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    expect(invoke).toHaveBeenCalledWith('scan_installation', { installationId: 'game' });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(4);
    expect(container.querySelector('.addon-update-state')).toBeNull();
    expect(button('Scanning…').disabled).toBe(true);
    await act(async () => { finishScan?.(); });
    const ordering = () => Array.from(container.querySelectorAll('.folder-name'), (element) => element.textContent);
    expect(ordering()).toEqual(['B Github', 'D CurseForge', 'A Current', 'C Missing']);
    expect(container.querySelectorAll('.addon-update-state')).toHaveLength(2);
    await act(async () => { button('List').click(); });
    expect(ordering()).toEqual(['B Github', 'D CurseForge', 'A Current', 'C Missing']);
    const curseforgeCard = Array.from(container.querySelectorAll('.addon-card')).find((card) => card.textContent?.includes('D CurseForge'));
    await act(async () => { curseforgeCard?.querySelector<HTMLButtonElement>('.primary-button')?.click(); });
    expect(invoke).toHaveBeenCalledWith('list_remote_releases', { provider: 'curseforge', addonId: '42' });
    expect(button('Update to 2.0')).toBeTruthy();
  });

  it('switches layouts without losing add-on details or actions', async () => {
    const region = container.querySelector<HTMLElement>('[role="region"][aria-label="Add-ons"]');
    expect(region?.tabIndex).toBe(0);
    expect(button('Grid').getAttribute('aria-pressed')).toBe('true');
    expect(button('List').getAttribute('aria-pressed')).toBe('false');
    expect(container.querySelector('.addon-list')).toBeNull();

    button('List').focus();
    expect(document.activeElement).toBe(button('List'));
    await act(async () => { button('List').click(); });
    expect(button('List').getAttribute('aria-pressed')).toBe('true');
    expect(button('Grid').getAttribute('aria-pressed')).toBe('false');
    expect(container.querySelector('.addon-list')?.textContent).toContain('Example add-on');
    expect(container.querySelector('.addon-list')?.textContent).toContain('v1.0');

    await act(async () => { button('Adopt add-on').click(); });
    expect(invoke).toHaveBeenCalledWith('adopt_addon', { folderId: 'addon' });

    await act(async () => { button('Grid').click(); });
    expect(button('Grid').getAttribute('aria-pressed')).toBe('true');
    expect(container.querySelector('.addon-list')).toBeNull();
    expect(container.textContent).toContain('Example add-on');
  });

  it('lists providers in saved priority and persists accessible reordering', async () => {
    let order = [
      { id: 'github', name: 'GitHub', scanEnabled: true },
      { id: 'curseforge', name: 'CurseForge', scanEnabled: true },
    ];
    invoke.mockImplementation((command: string, args?: { providerIds: string[] }) => {
      if (command === 'list_providers') return Promise.resolve(order);
      if (command === 'set_provider_order') {
        order = args!.providerIds.map((id) => order.find((provider) => provider.id === id)!);
      }
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      return Promise.resolve();
    });
    await act(async () => { button('Providers').click(); });

    const up = container.querySelector<HTMLButtonElement>('[aria-label="Move GitHub up"]');
    const down = container.querySelector<HTMLButtonElement>('[aria-label="Move GitHub down"]');
    expect(button('Providers').getAttribute('aria-current')).toBe('page');
    expect(up?.disabled).toBe(true);
    expect(down?.disabled).toBe(false);
    expect(container.querySelector('.provider-row')?.textContent).toContain('1. GitHub');
    const toggle = container.querySelector<HTMLInputElement>('[aria-label="Enable GitHub for scans"]')!;
    expect(toggle.checked).toBe(true);
    await act(async () => { toggle.click(); });
    expect(invoke).toHaveBeenCalledWith('set_provider_scan_enabled', { providerId: 'github', enabled: false });
    expect(toggle.checked).toBe(false);
    down?.focus();
    await act(async () => { down?.click(); });

    expect(invoke).toHaveBeenCalledWith('set_provider_order', { providerIds: ['curseforge', 'github'] });
    expect(container.querySelector('.provider-row')?.textContent).toContain('1. CurseForge');
    expect(container.querySelector('.provider-announcement')?.textContent).toBe('GitHub moved to priority 2.');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Move GitHub up');
    await act(async () => { button('My Add-ons').click(); });
    await act(async () => { button('Providers').click(); });
    expect(container.querySelector('.provider-row')?.textContent).toContain('1. CurseForge');
  });

  it('disables reordering while saving and keeps the saved order on failure', async () => {
    let rejectSave: ((reason: string) => void) | undefined;
    invoke.mockImplementation((command: string) => {
      if (command === 'list_providers') return Promise.resolve([
        { id: 'github', name: 'GitHub' }, { id: 'curseforge', name: 'CurseForge' },
      ]);
      if (command === 'set_provider_order') return new Promise((_, reject) => { rejectSave = reject; });
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      return Promise.resolve();
    });
    await act(async () => { button('Providers').click(); });
    await act(async () => { container.querySelector<HTMLButtonElement>('[aria-label="Move GitHub down"]')?.click(); });
    expect(container.querySelector('[aria-label="Provider priority"]')?.getAttribute('aria-busy')).toBe('true');
    expect(Array.from(container.querySelectorAll<HTMLButtonElement>('.provider-row button')).every((item) => item.disabled)).toBe(true);
    await act(async () => { rejectSave?.('Could not save provider order'); });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Could not save provider order');
    expect(container.querySelector('.provider-row')?.textContent).toContain('1. GitHub');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Move GitHub down');
  });

  it('reports provider loading failure instead of displaying a default order', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'list_providers') return Promise.reject('Provider database unavailable');
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      return Promise.resolve();
    });
    await act(async () => { button('Providers').click(); });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Provider database unavailable');
    expect(container.querySelector('.provider-list')).toBeNull();
  });

  it.each([['github', 'GitHub'], ['curseforge', 'CurseForge']])('shows and clears the %s tag after a partial scan error', async (provider, label) => {
    let matched = true;
    invoke.mockImplementation((command: string) => {
      if (command === 'scan_installation') return Promise.reject('Another add-on: provider rate limit reached');
      if (command === 'clear_addon_provider') matched = false;
      if (command === 'list_addons') return Promise.resolve([{
        id: 'addon', relativePath: 'Example', status: 'unmanaged', newSincePreviousScan: false,
        modules: [{ relativePath: 'Example.toc', title: 'Example add-on', version: '1.0', warnings: [] }],
        providerRef: matched ? {
          provider, projectId: 'owner/example', latestVersion: 'v2.0',
          lastCheckedAt: '2027-01-02T12:00:00Z', lastError: 'Request timed out',
        } : null,
      }]);
      return Promise.resolve();
    });
    await act(async () => { button('Rescan').click(); });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Another add-on');
    expect(container.querySelector('.addon-heading .provider-badge')?.textContent).toBe(label);
    expect(container.querySelector('.addon-provider')?.textContent).toContain('owner/example');
    expect(container.querySelector('.addon-provider')?.textContent).toContain('Latest release: v2.0');
    expect(container.querySelector('.addon-provider')?.textContent).toContain('Request timed out');
    expect(container.querySelector('.match-announcement')).toBeNull();
    await act(async () => { button('Clear provider match').click(); });
    expect(invoke).toHaveBeenCalledWith('clear_addon_provider', { folderId: 'addon' });
    expect(container.querySelector('.provider-badge')).toBeNull();
    expect(container.querySelector('.addon-provider')).toBeNull();
    expect(document.activeElement).toBe(button('Rescan'));
    expect(container.querySelector('[role="status"]')?.textContent).toContain('Provider match cleared');
    expect(invoke.mock.calls.filter(([command]) => command === 'scan_installation')).toHaveLength(1);
  });

  it('clears a persisted match without a scan and reports reset failures without a success message', async () => {
    let matched = true;
    let failClear = true;
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
      ]);
      if (command === 'clear_addon_provider') {
        if (failClear) return Promise.reject('Could not clear provider match');
        matched = false;
      }
      if (command === 'list_addons') return Promise.resolve([{
        id: 'addon', relativePath: 'Example', status: 'unmanaged', modules: [], newSincePreviousScan: false,
        providerRef: matched ? {
          provider: 'github', projectId: 'owner/example', latestVersion: 'v2',
          lastCheckedAt: null, lastError: null,
        } : null,
      }]);
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Clear provider match').click(); });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Could not clear provider match');
    expect(container.querySelector('.match-announcement')).toBeNull();
    expect(container.querySelector('.addon-provider')).not.toBeNull();
    failClear = false;
    await act(async () => { button('Clear provider match').click(); });
    expect(container.querySelector('.addon-provider')).toBeNull();
    expect(document.activeElement).toBe(button('Rescan'));
    expect(container.querySelector('.match-announcement')?.textContent).toContain('Provider match cleared');
    expect(invoke.mock.calls.filter(([command]) => command === 'scan_installation')).toEqual([
      ['scan_installation', { installationId: 'game' }],
    ]);
  });

  it('does not display scan results from a previously selected installation', async () => {
    let finishScan: (() => void) | undefined;
    invoke.mockImplementation((command: string, args?: { installationId: string }) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
        { id: 'other', name: 'Classic', addonsPath: '/Classic/AddOns', lastScannedAt: null },
      ]);
      if (command === 'scan_installation') return new Promise<void>((resolve) => { finishScan = resolve; });
      if (command === 'list_addons') return Promise.resolve([{
        id: args?.installationId, relativePath: args?.installationId, status: 'unmanaged',
        newSincePreviousScan: false, modules: [], providerRef: null,
      }]);
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    expect(button('Scanning…').disabled).toBe(true);
    expect(button('Add installation').disabled).toBe(true);
    expect(button('Add installation').title).toContain('Wait for the current scan');
    const selector = container.querySelector<HTMLSelectElement>('select')!;
    await act(async () => {
      selector.value = 'other';
      selector.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await act(async () => { finishScan?.(); });
    expect(container.querySelector('.folder-name')?.textContent).toBe('other');
    expect(button('Scanning…').disabled).toBe(true);
    await act(async () => { finishScan?.(); });
    expect(button('Rescan').disabled).toBe(false);
  });

  it('refreshes local mutations immediately and queues a provider check for the affected installation', async () => {
    const pending = new Map<string, () => void>();
    let deleted = false;
    invoke.mockImplementation((command: string, args?: { installationId: string }) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
        { id: 'other', name: 'Classic', addonsPath: '/Classic/AddOns', lastScannedAt: null },
      ]);
      if (command === 'scan_installation') return new Promise<void>((resolve) => {
        pending.set(args!.installationId, resolve);
      });
      if (command === 'delete_addon_folder') {
        deleted = true;
        return Promise.resolve();
      }
      if (command === 'list_addons') return Promise.resolve([{
        id: args?.installationId, relativePath: args?.installationId,
        status: args?.installationId === 'other' && deleted ? 'missing' : 'unmanaged',
        newSincePreviousScan: false, modules: [], providerRef: null,
      }]);
      return Promise.resolve([]);
    });
    vi.mocked(window.confirm).mockReturnValue(true);
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    const selector = container.querySelector<HTMLSelectElement>('select')!;
    await act(async () => {
      selector.value = 'other';
      selector.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await act(async () => { button('Delete').click(); });
    expect(invoke).toHaveBeenCalledWith('delete_addon_folder', { folderId: 'other' });
    expect(container.querySelector('.status')?.textContent).toBe('missing');
    expect(container.querySelector('.delete-button')).toBeNull();
    expect(invoke.mock.calls.filter(([command]) => command === 'scan_installation')).toEqual([
      ['scan_installation', { installationId: 'game' }],
    ]);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    await act(async () => { pending.get('game')?.(); });
    expect(invoke).toHaveBeenCalledWith('scan_installation', { installationId: 'other' });
    expect(container.querySelector('.folder-name')?.textContent).toBe('other');
    expect(button('Scanning…').disabled).toBe(true);
    await act(async () => { pending.get('other')?.(); });
    expect(button('Rescan').disabled).toBe(false);
    expect(container.querySelector('.status')?.textContent).toBe('missing');
  });

  it('coalesces multiple mutations during a scan and refreshes after a stale scan error', async () => {
    const pending: Array<{ resolve: () => void; reject: (reason: string) => void }> = [];
    const removed = new Set<string>();
    invoke.mockImplementation((command: string, args?: { folderId: string }) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
      ]);
      if (command === 'scan_installation') return new Promise<void>((resolve, reject) => {
        pending.push({ resolve, reject });
      });
      if (command === 'delete_addon_folder') {
        removed.add(args!.folderId);
        return Promise.resolve();
      }
      if (command === 'list_addons') return Promise.resolve(['First', 'Second'].map((id) => ({
        id, relativePath: id, status: removed.has(id) ? 'missing' : 'unmanaged',
        newSincePreviousScan: false, modules: [], providerRef: null,
      })));
      return Promise.resolve([]);
    });
    vi.mocked(window.confirm).mockReturnValue(true);
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Delete').click(); });
    await act(async () => { button('Delete').click(); });
    expect(container.querySelectorAll('.status-missing')).toHaveLength(2);
    expect(pending).toHaveLength(1);
    await act(async () => { pending[0].reject('Add-ons changed during the release check.'); });
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(pending).toHaveLength(2);
    expect(invoke).toHaveBeenLastCalledWith('scan_installation', { installationId: 'game', refreshLocal: false });
    await act(async () => { pending[1].resolve(); });
    expect(pending).toHaveLength(2);
    expect(button('Rescan').disabled).toBe(false);
  });

  it('requires confirmation before deleting an add-on', async () => {
    const confirmMock = vi.mocked(window.confirm);
    confirmMock.mockReturnValue(false);

    await act(async () => { button('Delete').click(); });
    expect(confirmMock).toHaveBeenCalledWith('Delete "Example" from this installation?');
    expect(invoke).not.toHaveBeenCalledWith('delete_addon_folder', expect.anything());

    confirmMock.mockReturnValue(true);
    await act(async () => { button('Delete').click(); });
    expect(invoke).toHaveBeenCalledWith('delete_addon_folder', { folderId: 'addon' });
  });

  it('keeps the empty state visible when switching layouts', async () => {
    invoke.mockResolvedValue([]);
    await act(async () => { button('Rescan').click(); });
    await act(async () => { button('List').click(); });

    expect(button('List').getAttribute('aria-pressed')).toBe('true');
    expect(container.textContent).toContain('No add-ons found in the selected AddOns directory.');
  });

  it('shows descriptive warning text when hovering the warning count', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'list_addons') {
        return Promise.resolve([{
          id: 'addon', relativePath: 'Example', status: 'unmanaged', newSincePreviousScan: false,
          modules: [{
            relativePath: 'Example.toc',
            title: 'Example add-on',
            warnings: [
              'Line 1 is not a metadata header',
              'Line 4 has a malformed metadata header',
            ],
          }],
        }]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Rescan').click(); });

    const warning = container.querySelector<HTMLElement>('.warning');
    expect(warning?.textContent).toBe('Warnings: 2');
    expect(warning?.getAttribute('title')).toBe(
      'Line 1 is not a metadata header\nLine 4 has a malformed metadata header',
    );
  });

  it('searches installed add-ons by name or folder and shows when no results match', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'list_addons') {
        return Promise.resolve([
          {
            id: 'addon-one', relativePath: 'QuestHelper', status: 'adopted', newSincePreviousScan: false,
            modules: [{ relativePath: 'QuestHelper/QuestHelper.toc', title: 'Quest Helper', author: 'A. Dev', warnings: [] }],
          },
          {
            id: 'addon-two', relativePath: 'AuctionTools', status: 'unmanaged', newSincePreviousScan: false,
            modules: [{ relativePath: 'AuctionTools/AuctionTools.toc', title: 'Auction Tools', author: 'B. Dev', warnings: [] }],
          },
        ]);
      }
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Rescan').click(); });

    const search = container.querySelector<HTMLInputElement>('[aria-label="Search installed add-ons"]');
    expect(search).not.toBeNull();
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'qUeSt');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(1);
    expect(container.querySelector('.addon-card')?.textContent).toContain('Quest Helper');
    expect(container.querySelector('.addon-card')?.textContent).not.toContain('Auction Tools');

    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'AuctionTools');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(1);
    expect(container.querySelector('.addon-card')?.textContent).toContain('Auction Tools');

    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'missing-addon');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('.addon-card')).toHaveLength(0);
    expect(container.textContent).toContain('No add-ons match your search.');
  });

  it('creates a named installation only after the user saves', async () => {
    open.mockResolvedValue('/new/_classic_era_/Interface/AddOns');
    invoke.mockImplementation((command: string) => {
      if (command === 'add_installation') {
        return Promise.resolve({ id: 'new', name: 'Classic', flavor: 'classic-mists', addonsPath: '/new/_classic_era_/Interface/AddOns', lastScannedAt: null });
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });

    await act(async () => { button('Add installation').click(); });
    expect(invoke).not.toHaveBeenCalledWith('add_installation', expect.anything());
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    expect(input).not.toBeNull();
    expect(document.activeElement).toBe(input);
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  Classic  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const flavor = container.querySelector<HTMLSelectElement>('#installation-flavor')!;
    expect(flavor.value).toBe('classic-era');
    await act(async () => { flavor.value = 'classic-mists'; flavor.dispatchEvent(new Event('change', { bubbles: true })); });
    await act(async () => { button('Save').click(); });

    expect(invoke).toHaveBeenCalledWith('add_installation', { name: 'Classic', addonsPath: '/new/_classic_era_/Interface/AddOns', flavor: 'classic-mists' });
    expect(container.querySelector('select')?.value).toBe('new');
    expect(container.querySelector('select')?.textContent).toContain('Classic');
    expect(container.querySelectorAll<HTMLSelectElement>('.topbar select')[1].value).toBe('classic-mists');
    expect(document.activeElement).toBe(button('Add installation'));
  });

  it('persists a changed installation flavour and rechecks provider releases', async () => {
    const selector = container.querySelectorAll<HTMLSelectElement>('.topbar select')[1];
    await act(async () => { selector.value = 'classic-era'; selector.dispatchEvent(new Event('change', { bubbles: true })); });
    expect(invoke).toHaveBeenCalledWith('set_installation_flavor', { installationId: 'game', flavor: 'classic-era' });
    expect(invoke).toHaveBeenCalledWith('scan_installation', { installationId: 'game', refreshLocal: false });
    expect(selector.value).toBe('classic-era');
  });

  it('cancels a new installation without creating it', async () => {
    open.mockResolvedValue('/new/AddOns');
    await act(async () => { button('Add installation').click(); });
    await act(async () => { button('Cancel').click(); });

    expect(invoke).not.toHaveBeenCalledWith('add_installation', expect.anything());
    expect(container.querySelector('#installation-name')).toBeNull();
    expect(document.activeElement).toBe(button('Add installation'));
  });

  it('reports an already-added directory without silently renaming it', async () => {
    open.mockResolvedValue('/AddOns');
    invoke.mockImplementation((command: string) => {
      if (command === 'add_installation') {
        return Promise.resolve({ id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null });
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });
    await act(async () => { button('Add installation').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, 'Different');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });

    expect(container.textContent).toContain('This folder is already added as "WoW".');
    expect(invoke).not.toHaveBeenCalledWith('rename_installation', expect.anything());
    expect(container.querySelector('select')?.textContent).toContain('WoW');
  });

  it('renames the selected installation and keeps it selected', async () => {
    await act(async () => { button('Rename').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    expect(input?.value).toBe('WoW');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  Retail  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });

    expect(invoke).toHaveBeenCalledWith('rename_installation', { installationId: 'game', name: 'Retail' });
    expect(container.querySelector('select')?.value).toBe('game');
    expect(container.querySelector('select')?.textContent).toContain('Retail');
    expect(document.activeElement).toBe(button('Rename'));
  });

  it('rejects blank names and cancels without changing the installation', async () => {
    await act(async () => { button('Rename').click(); });
    const input = container.querySelector<HTMLInputElement>('#installation-name');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, '  ');
      input?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save').click(); });
    expect(container.textContent).toContain('Enter an installation name.');
    expect(input?.getAttribute('aria-invalid')).toBe('true');
    expect(invoke).not.toHaveBeenCalledWith('rename_installation', expect.anything());

    await act(async () => { button('Cancel').click(); });
    expect(container.querySelector('#installation-name')).toBeNull();
    expect(container.querySelector('select')?.textContent).toContain('WoW');
    expect(document.activeElement).toBe(button('Rename'));
  });

  it('shows a save error without dismissing the rename form', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'rename_installation') return Promise.reject('Database unavailable');
      if (command === 'list_managed_packages') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve([]);
    });
    await act(async () => { button('Rename').click(); });
    await act(async () => { button('Save').click(); });

    expect(container.textContent).toContain('Database unavailable');
    expect(container.querySelector<HTMLInputElement>('#installation-name')?.value).toBe('WoW');
    expect(container.querySelector('#installation-name')?.getAttribute('aria-invalid')).not.toBe('true');
    expect(document.activeElement).toBe(container.querySelector('#installation-name'));
    expect(container.querySelector('select')?.textContent).toContain('WoW');
  });

  it('installs a local ZIP and refreshes management state', async () => {
    open.mockResolvedValue('/tmp/Example.zip');
    invoke.mockImplementation((command: string) => {
      if (command === 'install_local_zip') {
        return Promise.resolve({
          id: 'package',
          installationId: 'game',
          name: 'Example',
          enabled: true,
          sourceName: 'Example.zip',
          folders: ['Example'],
          backupPath: '/tmp/backup',
        });
      }
      if (command === 'list_managed_packages') {
        return Promise.resolve([{
          id: 'package',
          installationId: 'game',
          name: 'Example',
          enabled: true,
          sourceName: 'Example.zip',
          folders: ['Example'],
          backupPath: '/tmp/backup',
        }]);
      }
      if (command === 'list_addons') return Promise.resolve([]);
      if (command === 'list_addon_operations') return Promise.resolve([]);
      return Promise.resolve();
    });

    await act(async () => { button('Install ZIP').click(); });

    expect(invoke).toHaveBeenCalledWith('install_local_zip', {
      installationId: 'game',
      archivePath: '/tmp/Example.zip',
    });
    expect(container.textContent).toContain('Example');
  });

  it('lets the user configure a CurseForge key without retaining the value', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    expect(container.textContent).toContain('Add your CurseForge API key');
    const keyInput = container.querySelector<HTMLInputElement>('#curseforge-api-key');
    expect(keyInput?.type).toBe('password');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(keyInput, 'secret-key-value');
      keyInput?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save key').click(); });

    expect(invoke).toHaveBeenCalledWith('set_curseforge_api_key', { apiKey: 'secret-key-value' });
    expect(keyInput?.value).toBe('');
    expect(container.textContent).toContain('A key is configured securely by the app.');
    expect(container.textContent).not.toContain('secret-key-value');
  });

  it('links GitHub results to their full repository names', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'search_remote_addons') return Promise.resolve([{
        provider: 'github', id: 'owner/raid', name: 'raid', summary: '',
        websiteUrl: 'https://github.com/owner/raid',
      }]);
      return Promise.resolve([]);
    });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    const link = container.querySelector<HTMLAnchorElement>('.remote-addon-card a');
    expect(link?.textContent).toContain('owner/raid');
    expect(link?.href).toBe('https://github.com/owner/raid');
    expect(link?.target).toBe('_blank');
  });

  it('shows CurseForge search results, release metadata, and the empty state', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        return Promise.resolve([{
          provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: 'Raid planning tools',
          websiteUrl: 'https://example.invalid/addon',
        }]);
      }
      if (command === 'list_remote_releases') {
        return Promise.resolve([{
          id: 'release-1', displayName: '1.2.0', fileName: 'RaidHelper.zip',
          releaseType: 'Release', gameVersions: ['11.0.2'], available: true,
        }]);
      }
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    expect(invoke).toHaveBeenCalledWith('search_remote_addons', { query: 'raid' });
    expect(container.textContent).toContain('Raid Helper');
    expect(container.textContent).toContain('CurseForge');
    expect(container.textContent).toContain('Raid planning tools');
    expect(container.querySelector('.repo-link')).toBeNull();

    await act(async () => { button('View releases').click(); });
    expect(invoke).toHaveBeenCalledWith('list_remote_releases', { provider: 'CurseForge', addonId: '42' });
    expect(container.textContent).toContain('Reported game versions: 11.0.2');
    expect(container.textContent).toContain('Compatibility is based on reported game versions or ZIP names');
    expect(container.textContent).toContain('RaidHelper.zip');

    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') return Promise.resolve([]);
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });
    await act(async () => { button('Search').click(); });
    expect(container.textContent).toContain('No add-ons found. Try a different search.');
  });

  it('reports remote search failures accessibly', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(false);
      if (command === 'search_remote_addons') return Promise.reject('CurseForge key unavailable');
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'something');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Search failed: CurseForge key unavailable');
  });

  it.each([
    ['github', 'owner/example', 'another/example', 'githubUpdate', 'githubVersion'],
    ['curseforge', '42', '43', 'curseforgeUpdate', 'curseforgeVersion'],
  ])('offers updates only for newer %s releases matching the installed project', async (provider, projectId, unrelatedId, targetKey, versionKey) => {
    let version = [1, 9, 0, 0];
    const zip = { id: '12', name: 'Example-retail.zip', compatibleFlavors: ['retail'] };
    const classicZip = { id: '13', name: 'Example-classic.zip', compatibleFlavors: ['classic-era'] };
    invoke.mockImplementation((command: string, args?: { installationId: string; addonId: string; releaseId: string; assetId: string }) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'Retail', flavor: 'retail', addonsPath: '/AddOns', lastScannedAt: null },
        { id: 'other', name: 'Classic', flavor: 'classic-era', addonsPath: '/Classic/AddOns', lastScannedAt: null },
      ]);
      if (command === 'list_addons') return Promise.resolve(args?.installationId === 'game' ? [{
        id: 'addon', relativePath: 'Example', status: 'unmanaged', modules: [{ relativePath: 'Example.toc', version: `${version[0]}.${version[1]}`, warnings: [] }],
        [targetKey]: { projectId, version },
      }] : [{ id: 'unrelated', relativePath: 'Example', status: 'unmanaged', modules: [{ relativePath: 'Example.toc', version: '1.0', warnings: [] }], [targetKey]: { projectId: unrelatedId, version: [1, 0, 0, 0] } }]);
      if (command === 'search_remote_addons') return Promise.resolve([{ provider, id: projectId, name: 'Example', summary: '' }]);
      if (command === 'list_remote_releases') return Promise.resolve([
        { id: 'incompatible', displayName: 'Classic only', [versionKey]: [2, 0, 0, 0], fileName: classicZip.name, releaseType: 'release', available: true, updateAssets: [classicZip], gameVersions: [], compatibleFlavors: ['classic-era'] },
        { id: 'new', displayName: 'Latest', ...(provider === 'github' ? { tagName: 'v1.10' } : { displayName: 'v1.10' }), [versionKey]: [1, 10, 0, 0], fileName: zip.name, releaseType: 'release', available: true, updateAssets: provider === 'github' ? [zip, classicZip] : [zip], gameVersions: [], compatibleFlavors: provider === 'github' ? ['retail', 'classic-era'] : ['retail'] },
        { id: 'current', displayName: 'v1.9', tagName: 'v1.9', [versionKey]: [1, 9, 0, 0], fileName: zip.name, releaseType: 'release', available: true, updateAssets: [zip], gameVersions: [] },
        { id: 'old', displayName: 'v1.8', tagName: 'v1.8', [versionKey]: [1, 8, 0, 0], fileName: zip.name, releaseType: 'release', available: true, updateAssets: [zip], gameVersions: [] },
        { id: 'preview', displayName: 'v2.0-beta', fileName: zip.name, releaseType: 'beta', available: true, gameVersions: [] },
      ]);
      if (command === `update_${provider}_addon`) {
        expect(args).toEqual({ installationId: 'game', addonId: projectId, releaseId: 'new', assetId: '12' });
        version = [1, 10, 0, 0];
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'example');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });
    expect(container.querySelector('.installed-version')?.textContent).toContain('1.9');
    expect(container.querySelectorAll('.release-update-actions button')).toHaveLength(1);
    expect(container.querySelector('.release-options')?.textContent).toContain('Older than installed');
    expect(container.querySelector('.release-options')?.textContent).toContain('Incompatible with Retail');
    const selector = container.querySelector<HTMLSelectElement>('select')!;
    await act(async () => { selector.value = 'other'; selector.dispatchEvent(new Event('change', { bubbles: true })); });
    expect(container.querySelectorAll('.release-update-actions button')).toHaveLength(0);
    await act(async () => { selector.value = 'game'; selector.dispatchEvent(new Event('change', { bubbles: true })); });
    await act(async () => { button('Update to v1.10').click(); });
    expect(invoke).toHaveBeenCalledWith(`update_${provider}_addon`, { installationId: 'game', addonId: projectId, releaseId: 'new', assetId: '12' });
    expect(container.querySelector('.installed-version')?.textContent).toContain('1.10');
    expect(container.querySelectorAll('.release-update-actions button')).toHaveLength(0);
    expect(container.textContent).toContain('Updated to v1.10. Backup retained.');
  });

  it('offers the Skycoat update without a GitHub TOC reference and confirms the four-folder bundle', async () => {
    const names = ['Skycoat', 'Skycoat_BetterBlizzFrames', 'Skycoat_Palettes', 'Skycoat_Preview'];
    let version = [1, 0, 4, 0];
    const addon = { provider: 'github', id: 'simonjacknine/skycoat', name: 'skycoat', summary: '' };
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') return Promise.resolve([{ id: 'game', name: 'Forever', addonsPath: '/AddOns', lastScannedAt: null }]);
      if (command === 'list_addons') return Promise.resolve(names.map((name, index) => ({
        id: name, relativePath: name, status: 'unmanaged', modules: [{ relativePath: `${name}.toc`, version: `1.0.${version[2]}`, warnings: [] }],
        githubUpdate: { projectId: null, version, localName: name.toLowerCase(), partOf: index === 0 ? null : 'skycoat', inferred: true },
      })));
      if (command === 'search_remote_addons') return Promise.resolve([addon]);
      if (command === 'list_remote_releases') return Promise.resolve([{ id: '505290270', displayName: 'Skycoat 1.0.5', tagName: 'v1.0.5', githubVersion: [1, 0, 5, 0], fileName: 'Skycoat-1.0.5.zip', releaseType: 'release', available: true, updateAssets: [{ id: '977731005', name: 'Skycoat-1.0.5.zip' }], gameVersions: [] }]);
      if (command === 'update_github_addon') { version = [1, 0, 5, 0]; return Promise.resolve(); }
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'skycoat');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });
    expect(container.querySelector('.installed-version')?.textContent).toContain('1.0.4');
    expect(container.textContent).toContain('Possible local match: Skycoat, Skycoat_BetterBlizzFrames, Skycoat_Palettes, Skycoat_Preview');
    vi.mocked(window.confirm).mockReturnValue(false);
    await act(async () => { button('Update to v1.0.5').click(); });
    expect(window.confirm).toHaveBeenCalledWith(expect.stringContaining('simonjacknine/skycoat'));
    expect(invoke).not.toHaveBeenCalledWith('update_github_addon', expect.anything());
    vi.mocked(window.confirm).mockReturnValue(true);
    await act(async () => { button('Update to v1.0.5').click(); });
    expect(invoke).toHaveBeenCalledWith('update_github_addon', { installationId: 'game', addonId: 'simonjacknine/skycoat', releaseId: '505290270', assetId: '977731005', confirmedFolderIds: names });
    expect(container.querySelector('.installed-version')?.textContent).toContain('1.0.5');
    expect(container.querySelector('.release-update-actions button')).toBeNull();
  });

  it('shows release availability without offering remote installation', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        return Promise.resolve([{ provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: '', websiteUrl: null }]);
      }
      if (command === 'list_remote_releases') {
        return Promise.resolve([
          { id: 'old', displayName: 'Old build', fileName: 'old.zip', releaseType: 'Release', gameVersions: [], available: false },
          { id: 'current', displayName: 'Current build', fileName: 'current.zip', releaseType: 'Release', gameVersions: ['11.0.2'], available: true },
        ]);
      }
      return Promise.resolve([]);
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });

    expect(container.textContent).toContain('Download availability not confirmed');
    expect(container.textContent).toContain('New add-ons require a local ZIP.');
    expect(Array.from(container.querySelectorAll('button')).some((element) => element.textContent === 'Install selected release')).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith('install_remote_release', expect.anything());
  });

  it('ignores stale remote search responses', async () => {
    let resolveFirst: ((value: unknown) => void) | undefined;
    let searchCalls = 0;
    invoke.mockImplementation((command: string, args?: { query?: string }) => {
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') {
        searchCalls += 1;
        if (searchCalls === 1) return new Promise((resolve) => { resolveFirst = resolve; });
        return Promise.resolve([{ provider: 'CurseForge', id: 'new', name: `Result ${args?.query}`, summary: '', websiteUrl: null }]);
      }
      if (command === 'list_addons' || command === 'list_managed_packages' || command === 'list_addon_operations') {
        return Promise.resolve([]);
      }
      return Promise.resolve();
    });

    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    const submitQuery = async (value: string) => {
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, value);
        search?.dispatchEvent(new Event('input', { bubbles: true }));
      });
      await act(async () => { button(searchCalls === 0 ? 'Search' : 'Search again').click(); });
    };
    await submitQuery('first');
    await submitQuery('second');
    await act(async () => { resolveFirst?.([{ provider: 'CurseForge', id: 'old', name: 'Stale Result', summary: '', websiteUrl: null }]); });

    expect(container.textContent).toContain('Result second');
    expect(container.textContent).not.toContain('Stale Result');
  });

  it('does not replace a newly saved key status with an earlier status check', async () => {
    let resolveStatus: ((value: boolean) => void) | undefined;
    invoke.mockImplementation((command: string) => {
      if (command === 'has_curseforge_api_key') return new Promise((resolve) => { resolveStatus = resolve; });
      return Promise.resolve([]);
    });
    await act(async () => { button('Discover').click(); });
    const keyInput = container.querySelector<HTMLInputElement>('#curseforge-api-key');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(keyInput, 'secret-key-value');
      keyInput?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Save key').click(); });
    await act(async () => { resolveStatus?.(false); });
    expect(container.textContent).toContain('A key is configured securely by the app.');
  });

  it('finishes loading releases when the selected installation changes', async () => {
    let resolveReleases: ((value: unknown) => void) | undefined;
    invoke.mockImplementation((command: string) => {
      if (command === 'list_installations') return Promise.resolve([
        { id: 'game', name: 'WoW', addonsPath: '/AddOns', lastScannedAt: null },
        { id: 'other', name: 'Classic', addonsPath: '/Classic/AddOns', lastScannedAt: null },
      ]);
      if (command === 'has_curseforge_api_key') return Promise.resolve(true);
      if (command === 'search_remote_addons') return Promise.resolve([
        { provider: 'CurseForge', id: '42', name: 'Raid Helper', summary: '', websiteUrl: null },
      ]);
      if (command === 'list_remote_releases') return new Promise((resolve) => { resolveReleases = resolve; });
      return Promise.resolve([]);
    });
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    await act(async () => { root.render(<App />); });
    await act(async () => { button('Discover').click(); });
    const search = container.querySelector<HTMLInputElement>('#remote-addon-search');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search, 'raid');
      search?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => { button('Search').click(); });
    await act(async () => { button('View releases').click(); });
    const installation = container.querySelector<HTMLSelectElement>('select');
    await act(async () => {
      if (!installation) throw new Error('Installation selector not found');
      installation.value = 'other';
      installation.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await act(async () => {
      resolveReleases?.([{ id: '1', displayName: '1.0', fileName: 'raid.zip', releaseType: 'Release', gameVersions: [], available: true }]);
    });

    expect(container.textContent).not.toContain('Loading releases');
    expect(container.textContent).toContain('raid.zip');
    expect(container.textContent).toContain('New add-ons require a local ZIP.');
  });
});
