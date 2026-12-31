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
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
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

  it('keeps the empty state visible when switching layouts', async () => {
    invoke.mockResolvedValue([]);
    await act(async () => { button('Rescan').click(); });
    await act(async () => { button('List').click(); });

    expect(button('List').getAttribute('aria-pressed')).toBe('true');
    expect(container.textContent).toContain('No add-ons found in the selected AddOns directory.');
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
    open.mockResolvedValue('/new/AddOns');
    invoke.mockImplementation((command: string) => {
      if (command === 'add_installation') {
        return Promise.resolve({ id: 'new', name: 'Classic', addonsPath: '/new/AddOns', lastScannedAt: null });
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
    await act(async () => { button('Save').click(); });

    expect(invoke).toHaveBeenCalledWith('add_installation', { name: 'Classic', addonsPath: '/new/AddOns' });
    expect(container.querySelector('select')?.value).toBe('new');
    expect(container.querySelector('select')?.textContent).toContain('Classic');
    expect(document.activeElement).toBe(button('Add installation'));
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
});
