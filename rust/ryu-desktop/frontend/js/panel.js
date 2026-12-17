// The binder beside the game: the trainer card, the party as sleeves, the battle spread, the room.
// Nothing here decides what the data means — messages.js answers that; this only draws it.
//
// The page skeleton lives in index.html (the hooks are the ids); a state of `battle` on <html>
// closes the world sections and opens the fight, exactly as the proposal does.

import { binder, monOf, statusChips } from './messages.js';
import { sprite } from './sprites.js';
import {
  canAnswer,
  canCancel,
  canConfirm,
  canDismiss,
  tradeMons,
  tradeText,
} from './trades.js';
import { chartable } from './types.js';
import { battleActions, battleHint, battleText } from './battle.js';

const BADGE_SLOTS = 8;
const BATTERY_CELLS = 6;

export function createPanel(root, actions = {}) {
  const id = (name) => root.querySelector(`#${name}`);
  const el = {
    dot: id('panel-dot'),
    room: id('panel-room'),
    meName: id('me-name'),
    meOnline: id('me-online'),
    mePlace: id('me-place'),
    meRoom: id('me-room'),
    badgeSlots: id('badge-slots'),
    badgeCount: id('badge-count'),
    capText: id('cap-text'),
    party: id('party'),
    partyCount: id('party-count'),
    partyEmpty: id('party-empty'),
    fightLabel: id('fight-label'),
    fightPlace: id('fight-place'),
    duel: id('duel'),
    moves: id('moves'),
    movesEmpty: id('moves-empty'),
    throwBlock: id('throw-block'),
    throwNote: id('throw-note'),
    odds: id('odds'),
    switchNote: id('switch-note'),
    switchRow: id('switch-row'),
    friends: id('friends'),
    trades: id('trades'),
    battles: id('battles'),
    roomCount: id('room-count'),
    empty: id('empty'),
    error: id('panel-error'),
    chipBattle: id('chip-battle'),
    chips: {
      paused: id('chip-paused'),
      speed: id('chip-speed'),
      pad: id('chip-pad'),
      world: id('chip-world'),
    },
  };

  let lastKey = '';
  let lastState = null;
  // The friend being offered a Pokémon while the player picks which one of their own to give.
  let chooser = null;
  let tradeFocused = false;

  /** Draw one state. Redraws only when what the binder shows changed. */
  function render(state) {
    lastState = state;
    const model = binder(state);
    document.documentElement.dataset.state = model.battle ? 'battle' : 'world';
    const key = JSON.stringify([
      model, state.paused, state.speed, state.pad, state.world ?? null, state.trades ?? [],
      state.battle ?? null, chooser,
    ]);
    if (key === lastKey) {
      syncTradeFocus();
      return;
    }
    lastKey = key;
    drawTrainer(model, state);
    drawParty(model);
    drawFight(model, state);
    drawRoom(model);
    drawTrades(model, state);
    drawBattles(state);
    syncTradeFocus();
  }

  // A trade control that holds focus owns the keyboard; the game must not see its keys.
  function isTradeControl(node) {
    return Boolean(node && typeof node.closest === 'function'
      && node.closest('#trades, #battles, .trade-open'));
  }

  function setTradeFocus(next) {
    if (next === tradeFocused) return;
    tradeFocused = next;
    actions.onInputChange?.();
  }

  function syncTradeFocus() {
    setTradeFocus(isTradeControl(document.activeElement));
  }

  root.addEventListener('focusin', (event) => {
    setTradeFocus(isTradeControl(event.target));
  });

  root.addEventListener('focusout', (event) => {
    if (!isTradeControl(event.target)) return;
    setTradeFocus(isTradeControl(event.relatedTarget));
  });

  function openChooser(to) {
    chooser = { to };
    if (lastState) render(lastState);
    const first = el.trades?.querySelector('button');
    if (first && typeof first.focus === 'function') first.focus();
    syncTradeFocus();
    actions.onInputChange?.();
  }

  function closeChooser() {
    chooser = null;
    if (lastState) render(lastState);
    syncTradeFocus();
    actions.onInputChange?.();
  }

  function drawTrainer(model, state) {
    const { you } = model;
    el.meName.textContent = you.name || 'you';
    el.meOnline.textContent = you.online ? 'online' : 'away';
    el.meOnline.classList.toggle('on', you.online);
    el.mePlace.textContent = you.place ?? '\u2014';
    el.meRoom.textContent = model.roomName ?? '\u2014';

    const slots = [];
    for (let index = 0; index < BADGE_SLOTS; index += 1) {
      const slot = document.createElement('span');
      slot.className = 'slot';
      if (you.badges.count !== null && index < you.badges.count) slot.classList.add('held');
      slot.append(document.createElement('i'));
      slots.push(slot);
    }
    el.badgeSlots.replaceChildren(...slots);
    el.badgeCount.textContent = `${you.badges.count ?? DASH_NUMBER} / ${BADGE_SLOTS}`;

    const cap = you.cap;
    el.capText.textContent = cap.known
      ? [cap.boss, cap.level === null ? null : `Lv ${cap.level}`].filter(Boolean).join(' \u00b7 ')
      : 'not read yet';

    el.room.textContent = `room ${model.roomName ?? '\u2014'}`;
    el.dot.classList.toggle('live', model.online.count > 1);

    const chips = statusChips(state);
    for (const [name, node] of Object.entries(el.chips)) {
      const chip = chips.find((candidate) => candidate.key === name);
      node.hidden = !chip;
      if (chip) {
        node.textContent = chip.label;
        if (chip.title) node.title = chip.title;
        else node.removeAttribute('title');
      }
    }
    // The flag alone means "in a fight whose field has not been read": say so, rather than show
    // an empty spread.
    el.chipBattle.hidden = !(you.battle && model.fight === null);
  }

  function drawParty(model) {
    el.partyCount.textContent = model.caught === 0 ? 'nobody yet' : `${model.caught} caught`;
    el.party.replaceChildren(...model.party.map((mon, index) => sleeve(mon, index === 0)));
    el.partyEmpty.hidden = model.party.length > 0;
  }

  function drawFight(model, state) {
    const { fight } = model;
    if (!fight) {
      // In a fight whose field has not been read (or one that just ended): nothing stays on the
      // spread that a previous message put there. A link battle is never read; it says who with.
      const link = state?.battle?.phase === 'battle' ? state.battle : null;
      el.fightLabel.textContent = link ? 'Link battle' : 'Battle';
      el.fightPlace.textContent = model.you.place ?? '';
      el.duel.replaceChildren();
      el.moves.replaceChildren();
      el.movesEmpty.hidden = false;
      el.movesEmpty.textContent = link ? battleText(link) : 'The fight has not been read yet.';
      el.throwBlock.hidden = true;
      el.switchNote.textContent = '';
      el.switchRow.replaceChildren();
      return;
    }
    el.fightLabel.textContent = fight.label;
    el.fightPlace.textContent = model.you.place ?? '';

    const duel = [];
    for (const foe of fight.foes) duel.push(battleCard('foe', foe, fight.kind));
    duel.push(vsLine());
    duel.push(fight.mine ? battleCard('you', fight.mine, null) : emptyYou());
    el.duel.replaceChildren(...duel);

    el.moves.replaceChildren(...fight.moves.map(moveCard));
    el.movesEmpty.hidden = fight.moves.length > 0;
    el.movesEmpty.textContent = 'No moves read for the active slot yet.';

    const odds = fight.catch !== null;
    el.throwBlock.hidden = !odds;
    if (odds) {
      el.throwNote.textContent = fight.kind === 'wild' ? 'wild' : '';
      el.odds.replaceChildren(
        big(`${fight.catch}`, '%'),
        oddsColumn(fight.catch),
      );
    }

    const mine = fight.mine;
    el.switchNote.textContent = mine ? `${displayName(mine)} is out` : 'nobody read as out';
    el.switchRow.replaceChildren(...fight.switchRow.map(mini));
  }

  function drawRoom(model) {
    el.roomCount.textContent = `${model.online.count} of ${model.online.total} online`;
    el.friends.replaceChildren(...model.friends.map((friend) => roomCard(friend, openChooser)));
    el.empty.hidden = model.friends.length > 0;
    el.error.hidden = !model.error;
    if (model.error) el.error.textContent = model.error;
  }

  function drawTrades(model, state) {
    if (!el.trades) return;
    const trades = Array.isArray(state.trades) ? state.trades : [];
    const cards = [];
    if (chooser) cards.push(chooserCard(model, chooser));
    for (const trade of trades) cards.push(tradeCard(trade, model));
    el.trades.hidden = cards.length === 0;
    el.trades.replaceChildren(...cards);
  }

  function picker(list, onPick, { tradeId = null, action = 'pick' } = {}) {
    const row = document.createElement('div');
    row.className = 'trade-picks';
    list.forEach((mon, slot) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'trade-pick';
      button.setAttribute('data-trade-slot', String(slot));
      button.setAttribute('data-trade-action', action);
      if (tradeId !== null) button.setAttribute('data-trade-id', tradeId);
      button.setAttribute('aria-label', `Choose ${displayName(mon)}`);
      button.append(plate(mon, '34'));
      const name = document.createElement('span');
      name.className = 'nm';
      name.textContent = displayName(mon);
      button.append(name, levelPill(mon));
      button.addEventListener('click', () => onPick(slot));
      row.append(button);
    });
    return row;
  }

  function actionButton(label, action, tradeId, onClick) {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = action === 'confirm'
      ? `button small trade-act trade-${action} trade-confirm`
      : `button ghost small trade-act trade-${action}`;
    button.setAttribute('data-trade-action', action);
    if (tradeId) button.setAttribute('data-trade-id', tradeId);
    button.textContent = label;
    button.addEventListener('click', onClick);
    return button;
  }

  function tradeCard(trade, model) {
    const card = document.createElement('article');
    card.className = `tradecard is-${trade.phase}`;
    card.setAttribute('data-trade-id', trade.id);
    card.setAttribute('data-trade-role', trade.role);
    card.setAttribute('data-trade-phase', trade.phase);

    const head = document.createElement('div');
    head.className = 'trade-head';
    const title = document.createElement('span');
    title.className = 'trade-title';
    title.textContent = `Trade with ${trade.partner || 'a friend'}`;
    const tag = document.createElement('span');
    tag.className = 'trade-tag';
    tag.textContent = trade.role === 'partner' ? 'Incoming' : 'Your offer';
    head.append(title, tag);
    card.append(head);

    const mons = document.createElement('div');
    mons.className = 'trade-mons';
    for (const row of tradeMons(trade)) {
      mons.append(tradeMonRow(monOf(row.mon, tradeSlot(row.mon)), row.label));
    }
    if (mons.childElementCount > 0) card.append(mons);

    if (canAnswer(trade)) {
      if (model.party.length === 0) {
        const empty = document.createElement('p');
        empty.className = 'empty-line';
        empty.textContent = 'Your party is empty.';
        card.append(empty);
      } else {
        card.append(picker(model.party, (slot) => actions.answer?.(trade.id, slot), {
          tradeId: trade.id,
          action: 'pick',
        }));
      }
    }

    const line = document.createElement('p');
    line.className = 'trade-line';
    line.textContent = tradeText(trade);
    card.append(line);

    const row = document.createElement('div');
    row.className = 'trade-actions';
    if (canAnswer(trade)) {
      row.append(actionButton('Decline', 'decline', trade.id, () => actions.answer?.(trade.id, null)));
    }
    if (canConfirm(trade)) {
      row.append(actionButton('Confirm', 'confirm', trade.id, () => actions.confirm?.(trade.id)));
    }
    if (canCancel(trade)) {
      row.append(actionButton('Cancel', 'cancel', trade.id, () => actions.cancel?.(trade.id)));
    }
    if (canDismiss(trade)) {
      row.append(actionButton('Dismiss', 'dismiss', trade.id, () => actions.dismiss?.(trade.id)));
    }
    if (row.childElementCount > 0) card.append(row);

    return card;
  }

  function drawBattles(state) {
    if (!el.battles) return;
    const battle = state.battle ?? null;
    if (!battle) {
      el.battles.hidden = true;
      el.battles.replaceChildren();
      return;
    }
    el.battles.hidden = false;
    el.battles.replaceChildren(friendBattleCard(battle));
  }

  function friendBattleCard(battle) {
    const card = document.createElement('article');
    card.className = `tradecard battlecard is-${battle.phase}`;
    card.setAttribute('data-battle-id', battle.id);
    card.setAttribute('data-battle-role', battle.role);
    card.setAttribute('data-battle-phase', battle.phase);

    const head = document.createElement('div');
    head.className = 'trade-head';
    const title = document.createElement('span');
    title.className = 'trade-title';
    title.textContent = `Battle with ${battle.partner || 'a friend'}`;
    const tag = document.createElement('span');
    tag.className = 'trade-tag';
    tag.textContent = battle.role === 'accepter' ? 'Incoming' : 'Your invite';
    head.append(title, tag);
    card.append(head);

    const line = document.createElement('p');
    line.className = 'trade-line';
    line.textContent = battleText(battle);
    card.append(line);

    const hint = battleHint(battle);
    if (hint) {
      const note = document.createElement('p');
      note.className = 'battle-hint';
      note.setAttribute('role', 'status');
      note.textContent = hint;
      card.append(note);
    }

    const list = battleActions(battle);
    if (list.length > 0) {
      const row = document.createElement('div');
      row.className = 'trade-actions';
      for (const { action, label } of list) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = action === 'accept'
          ? `button small trade-act battle-act battle-${action}`
          : `button ghost small trade-act battle-act battle-${action}`;
        button.setAttribute('data-battle-action', action);
        button.setAttribute('data-battle-id', battle.id);
        button.textContent = label;
        button.addEventListener('click', () => {
          if (action === 'accept') actions.battleAccept?.(battle.id);
          else if (action === 'decline') actions.battleDecline?.(battle.id);
          else if (action === 'cancel') actions.battleCancel?.(battle.id);
          else if (action === 'dismiss') actions.battleDismiss?.(battle.id);
        });
        row.append(button);
      }
      card.append(row);
    }
    return card;
  }

  function chooserCard(model, active) {
    const card = document.createElement('article');
    card.className = 'tradecard trade-chooser';
    card.setAttribute('data-trade-to', active.to);

    const head = document.createElement('div');
    head.className = 'trade-head';
    const title = document.createElement('span');
    title.className = 'trade-title';
    title.textContent = `Offer a Pokémon to ${active.to}`;
    head.append(title);
    card.append(head);

    if (model.party.length === 0) {
      const empty = document.createElement('p');
      empty.className = 'empty-line';
      empty.textContent = 'Your party is empty.';
      card.append(empty);
    } else {
      card.append(picker(model.party, (slot) => {
        const to = active.to;
        chooser = null;
        if (lastState) render(lastState);
        syncTradeFocus();
        actions.onInputChange?.();
        actions.offer?.(to, slot);
      }, { action: 'offer' }));
    }

    const row = document.createElement('div');
    row.className = 'trade-actions';
    row.append(actionButton('Close', 'close', '', () => closeChooser()));
    card.append(row);
    return card;
  }

  return {
    render,
    /** True while a trade dialog holds focus or a chooser is open. */
    inputBlocked: () => Boolean(chooser) || tradeFocused,
  };
}

function tradeSlot(mon) {
  const slot = mon?.slot;
  return typeof slot === 'number' && Number.isFinite(slot) && slot >= 0 ? slot : 0;
}

/** One Pokémon on a trade card: who gives it and what it is. */
function tradeMonRow(mon, label) {
  const row = document.createElement('div');
  row.className = 'tmon';
  const tag = document.createElement('span');
  tag.className = 'k';
  tag.textContent = label;
  const info = document.createElement('div');
  info.className = 'ti';
  const name = document.createElement('span');
  name.className = 'nm';
  name.textContent = displayName(mon);
  info.append(name, levelPill(mon));
  row.append(tag, plate(mon, '38'), info);
  return row;
}

const DASH_NUMBER = '\u2014';

// ---- pieces ------------------------------------------------------------------------------------

function displayName(mon) {
  if (mon.egg) return 'Egg';
  return mon.nickname || mon.species || '???';
}

function plate(mon, size = null) {
  const box = document.createElement('div');
  box.className = 'plate';
  if (size !== null) box.style.setProperty('--p', size);
  box.append(sprite({ dex: mon.dex, shiny: mon.shiny, name: displayName(mon) }));
  return box;
}

function levelPill(mon) {
  const pill = document.createElement('span');
  pill.className = 'lv';
  pill.textContent = mon.egg ? 'Egg' : `Lv ${mon.level ?? '\u2014'}`;
  return pill;
}

function genderMark(mon) {
  if (!mon.genderMark) return null;
  const mark = document.createElement('span');
  mark.className = 'g';
  mark.textContent = mon.genderMark;
  mark.setAttribute('aria-label', mon.gender === 'M' ? 'male' : 'female');
  return mark;
}

function shinyMark(mon) {
  if (!mon.shiny) return null;
  const mark = document.createElement('i');
  mark.className = 'sh';
  mark.setAttribute('aria-label', 'shiny');
  mark.title = 'shiny';
  return mark;
}

function statusChip(status) {
  if (!status) return null;
  const chip = document.createElement('span');
  chip.className = 'st';
  chip.textContent = status;
  return chip;
}

function typeName(value) {
  return value === null || value === undefined ? 'unknown' : value;
}

/** One type pill; a type the chart does not know is drawn as unknown instead of coloured. */
function typePill(type) {
  const pill = document.createElement('span');
  pill.className = 'pill';
  if (type === null || !chartable(type)) {
    pill.classList.add('unknown');
    pill.textContent = typeName(type);
    return pill;
  }
  pill.style.setProperty('--t', `var(--type-${type.toLowerCase()})`);
  pill.textContent = type;
  return pill;
}

function battery(percent, extra = '') {
  const bar = document.createElement('span');
  bar.className = `bat${extra ? ` ${extra}` : ''}`;
  const ratio = percent === null ? 0 : Math.max(0, Math.min(1, percent / 100));
  if (percent !== null && ratio > 0 && ratio <= 0.2) bar.classList.add('low');
  else if (percent !== null && ratio <= 0.5) bar.classList.add('mid');
  if (percent === null) bar.classList.add('empty');
  const cells = [];
  for (let index = 0; index < BATTERY_CELLS; index += 1) {
    const cell = document.createElement('i');
    const fill = Math.max(0, Math.min(1, (ratio - index / BATTERY_CELLS) * BATTERY_CELLS));
    cell.style.setProperty('--w', `${(fill * 100).toFixed(0)}%`);
    cells.push(cell);
  }
  bar.append(...cells);
  return bar;
}

function hpText(mon) {
  const span = document.createElement('span');
  span.className = 'hpn';
  const strong = document.createElement('b');
  strong.textContent = mon.hp === null ? DASH_NUMBER : String(mon.hp);
  span.append(strong, document.createTextNode(` / ${mon.maxHp ?? DASH_NUMBER}`));
  return span;
}

/** A sleeve: the big party card. */
function sleeve(mon, lead) {
  const article = document.createElement('article');
  article.className = 'slv';
  if (lead) article.classList.add('lead');
  if (mon.dead) article.classList.add('dead');

  const column = document.createElement('div');
  column.className = 'col';

  const top = document.createElement('div');
  top.className = 'top';
  const name = document.createElement('span');
  name.className = 'nm';
  name.textContent = displayName(mon);
  top.append(name, levelPill(mon));

  const line = document.createElement('div');
  line.className = 'sp';
  const species = document.createElement('span');
  species.textContent = mon.egg ? 'not yet hatched' : mon.species || 'species unknown';
  line.append(species);
  for (const part of [genderMark(mon)]) if (part) line.append(part);
  if (mon.nature) line.append(dim(mon.nature));
  if (mon.ability) line.append(dim(mon.ability));
  const status = statusChip(mon.status);
  if (status) line.append(status);

  const row = document.createElement('div');
  row.className = 'batrow';
  const bar = battery(mon.percent);
  bar.setAttribute('role', 'img');
  bar.setAttribute('aria-label', `${mon.hp ?? 'unknown'} of ${mon.maxHp ?? 'unknown'} HP`);
  row.append(bar, hpText(mon));

  column.append(top, line, row);
  if (mon.item) {
    const item = document.createElement('span');
    item.className = 'chipitem';
    item.textContent = mon.item;
    column.append(item);
  }
  article.append(plate(mon), column);
  if (mon.shiny) {
    const mark = shinyMark(mon);
    if (mark) article.prepend(mark);
  }
  return article;
}

function dim(text) {
  const span = document.createElement('span');
  span.className = 'g';
  span.textContent = text;
  return span;
}

/** One side of the battle spread. `kind` is 'wild' or 'trainer' for the foe's tag. */
function battleCard(side, mon, kind) {
  const article = document.createElement('article');
  article.className = `bcard ${side}`;

  const column = document.createElement('div');
  column.className = 'col';

  const tags = document.createElement('div');
  tags.className = 'tagrow';
  const tag = document.createElement('span');
  tag.className = 'k';
  tag.textContent = side === 'foe' ? 'Them' : 'You';
  tags.append(tag);
  const note = document.createElement('span');
  note.className = 'w';
  if (side === 'foe') {
    note.textContent = kind === 'wild' ? 'wild' : kind === 'trainer' ? 'trainer' : 'unknown';
  } else {
    note.textContent = mon.status ? `active \u00b7 ${mon.status}` : 'active';
  }
  tags.append(note);

  const head = document.createElement('div');
  head.className = 'nm';
  const title = document.createElement('h3');
  title.textContent = side === 'foe' ? (mon.name ?? '???') : displayName(mon);
  head.append(title, levelPill(mon));
  const mark = genderMark(mon);
  if (mark) head.append(mark);
  const shiny = shinyMark(mon);
  if (shiny) head.append(shiny);

  const pills = document.createElement('div');
  pills.className = 'pills';
  if (mon.types.length === 0) {
    const pill = document.createElement('span');
    pill.className = 'pill unknown';
    pill.textContent = 'types unknown';
    pills.append(pill);
  } else {
    for (const type of mon.types) pills.append(typePill(type));
  }

  const hp = document.createElement('div');
  hp.className = 'hp';
  const bar = battery(mon.percent);
  bar.setAttribute('role', 'img');
  bar.setAttribute('aria-label', `${mon.hp ?? 'unknown'} of ${mon.maxHp ?? 'unknown'} HP`);
  hp.append(bar, hpText(mon));

  column.append(tags, head, pills, hp);
  article.append(plate(mon), column);
  return article;
}

/** The you-card when the active slot could not be matched: a plate and a plain "no reading". */
function emptyYou() {
  const article = document.createElement('article');
  article.className = 'bcard you';
  const column = document.createElement('div');
  column.className = 'col';
  const tags = document.createElement('div');
  tags.className = 'tagrow';
  const tag = document.createElement('span');
  tag.className = 'k';
  tag.textContent = 'You';
  const note = document.createElement('span');
  note.className = 'w';
  note.textContent = 'no reading';
  tags.append(tag, note);
  const head = document.createElement('div');
  head.className = 'nm';
  const title = document.createElement('h3');
  title.textContent = 'unknown';
  head.append(title);
  const line = document.createElement('p');
  line.className = 'empty-line';
  line.textContent = 'The fight does not say which party slot is out.';
  column.append(tags, head, line);
  const box = document.createElement('div');
  box.className = 'plate';
  box.append(sprite({ dex: null, name: 'unknown' }));
  article.append(box, column);
  return article;
}

function vsLine() {
  const line = document.createElement('div');
  line.className = 'vsline';
  for (let index = 0; index < 2; index += 1) {
    const rule = document.createElement('span');
    rule.className = 'l';
    line.append(rule);
  }
  const vs = document.createElement('span');
  vs.className = 'v';
  vs.textContent = 'VS';
  line.insertBefore(vs, line.lastChild);
  return line;
}

function moveCard(move) {
  const card = document.createElement('div');
  card.className = 'mv';
  if (move.type && chartable(move.type)) {
    card.style.setProperty('--t', `var(--type-${move.type.toLowerCase()})`);
  } else {
    card.style.setProperty('--t', 'var(--line-strong)');
  }
  if (move.vs.some((entry) => entry.cls === 'half')) card.classList.add('weak');

  const first = document.createElement('div');
  first.className = 'r1';
  const name = document.createElement('span');
  name.className = 'n';
  name.textContent = move.name;
  const type = document.createElement('span');
  type.className = 'ty';
  type.textContent = move.status ? 'Status' : typeName(move.type);
  first.append(name, type);

  const second = document.createElement('div');
  second.className = 'r2';
  const power = document.createElement('span');
  power.className = 'pw';
  power.textContent = move.powerLabel;
  second.append(power);
  for (const entry of move.vs) {
    const x = document.createElement('span');
    x.className = `x ${entry.cls}`;
    x.textContent = entry.text;
    if (entry.foe) {
      x.title = `against ${entry.foe}`;
      x.setAttribute('aria-label', `${entry.text} against ${entry.foe}`);
    }
    second.append(x);
  }

  card.append(first, second);
  return card;
}

function big(value, suffix) {
  const node = document.createElement('div');
  node.className = 'big';
  node.append(document.createTextNode(value));
  const unit = document.createElement('span');
  unit.textContent = suffix;
  node.append(unit);
  return node;
}

function oddsColumn(percent) {
  const column = document.createElement('div');
  column.className = 'col';
  const row = document.createElement('div');
  row.className = 'batrow';
  row.append(battery(percent, 'gold'));
  const key = document.createElement('div');
  key.className = 'k';
  key.textContent = 'before status bonus';
  column.append(row, key);
  return column;
}

/** A switch-row mini: sprite, name, hit points. */
function mini(mon) {
  const card = document.createElement('div');
  card.className = 'mini';
  if (mon.out) card.classList.add('out');
  if (mon.dead) card.classList.add('dead');
  const name = document.createElement('span');
  name.className = 'n';
  name.textContent = displayName(mon);
  const bar = document.createElement('span');
  bar.className = 'b';
  const fill = document.createElement('i');
  fill.style.width = `${mon.percent ?? 0}%`;
  if (mon.percent !== null && mon.percent <= 50) bar.classList.add('mid');
  bar.append(fill);
  card.append(sprite({ dex: mon.dex, shiny: mon.shiny, name: displayName(mon) }), name, bar);
  return card;
}

/** A friend's page in the room; an online friend also gets the Trade action. */
function roomCard(friend, onTrade) {
  const card = document.createElement('section');
  card.className = 'roomcard';
  if (friend.online) card.classList.add('on');

  const head = document.createElement('div');
  head.className = 'hd';
  head.append(plate(friend.lead ?? { dex: null, shiny: false }, '40'));

  const who = document.createElement('div');
  who.className = 'who';
  const name = document.createElement('div');
  name.className = 'nm';
  const dot = document.createElement('span');
  dot.className = 'dot';
  const label = document.createElement('span');
  label.textContent = friend.name;
  name.append(dot, label);
  const place = document.createElement('div');
  place.className = 'pl';
  place.textContent = friend.place ?? 'place unknown';
  who.append(name, place);

  const badges = document.createElement('span');
  badges.className = 'bdg';
  badges.append(document.createElement('i'));
  const count = document.createElement('span');
  count.textContent = friend.badges.count === null ? DASH_NUMBER : String(friend.badges.count);
  badges.append(count);

  head.append(who, badges);
  if (friend.onMap) {
    const tag = document.createElement('span');
    tag.className = 'world-tag';
    tag.setAttribute('data-world-tag', 'on-map');
    tag.textContent = 'on your map';
    head.append(tag);
  }
  if (friend.online) {
    const trade = document.createElement('button');
    trade.type = 'button';
    trade.className = 'button ghost small trade-open';
    trade.setAttribute('data-trade-to', friend.name);
    trade.textContent = 'Trade';
    trade.addEventListener('click', () => onTrade(friend.name));
    head.append(trade);
  }
  card.append(head);

  if (friend.party.length > 0) {
    const rows = document.createElement('div');
    rows.className = 'mons';
    for (const mon of friend.party) rows.append(roomMon(mon));
    card.append(rows);
  }
  return card;
}

function roomMon(mon) {
  const row = document.createElement('div');
  row.className = 'mon';
  if (mon.dead) row.classList.add('dead');
  const name = document.createElement('span');
  name.className = 'n';
  name.textContent = displayName(mon);
  const status = statusChip(mon.status);
  if (status) name.append(' ', status);
  const level = document.createElement('span');
  level.className = 'l';
  level.textContent = mon.egg ? 'egg' : String(mon.level ?? DASH_NUMBER);
  const bar = document.createElement('span');
  bar.className = 'b';
  if (mon.dead) bar.classList.add('dead');
  else if (mon.percent !== null && mon.percent <= 50) bar.classList.add('mid');
  const fill = document.createElement('i');
  fill.style.width = `${mon.percent ?? 0}%`;
  bar.append(fill);
  row.append(sprite({ dex: mon.dex, shiny: mon.shiny, name: displayName(mon) }), name, level, bar);
  return row;
}
