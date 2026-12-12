// The panel beside the game: the room's cards, drawn from the model in messages.js.
// Nothing here decides what the data means — it only puts it on screen.

import { cards, statusChips, DASH } from './messages.js';

/**
 * @param {object} elements the panel's nodes
 * @param {object} elements.cards   #cards
 * @param {object} elements.empty   #empty
 * @param {object} elements.error   #panel-error
 * @param {object} elements.room    #panel-room
 * @param {object} elements.name    #panel-name
 * @param {object} elements.dot     #panel-dot
 * @param {object} elements.chips   {paused, speed, pad} nodes
 */
export function createPanel(elements) {
  let lastKey = '';

  /** Draw one state. Redraws only when what the panel shows changed. */
  function render(state) {
    showStatus(state);
    const key = signature(state);
    if (key === lastKey) return;
    lastKey = key;

    const list = cards(state);
    elements.cards.replaceChildren(...list.map(playerCard));
    elements.empty.hidden = list.length > 1;
    elements.error.hidden = !state.error;
    if (state.error) elements.error.textContent = state.error;
    elements.room.textContent = state.room ? `room ${state.room}` : 'room —';
  }

  /** The player's name and the online dot: this survives a redraw of the cards. */
  function showStatus(state) {
    elements.name.textContent = state.youName;
    const chips = statusChips(state);
    for (const [key, node] of Object.entries(elements.chips)) {
      const chip = chips.find((candidate) => candidate.key === key);
      node.hidden = !chip;
      if (chip) node.textContent = chip.label;
    }
    elements.dot.classList.toggle('live', state.online.length > 0);
  }

  return { render };
}

/** A key that changes exactly when something visible changes. */
function signature(state) {
  return JSON.stringify([
    state.youName,
    state.room,
    state.online,
    state.me,
    state.players,
    state.paused,
    state.speed,
    state.pad,
    state.error,
  ]);
}

function playerCard(card) {
  const article = document.createElement('article');
  article.className = 'player';
  if (card.you) article.classList.add('you');
  if (!card.online) article.classList.add('offline');

  const head = document.createElement('div');
  head.className = 'player-head';
  const dot = document.createElement('span');
  dot.className = `dot${card.online ? ' live' : ''}`;
  dot.setAttribute('aria-hidden', 'true');
  const name = document.createElement('h3');
  name.textContent = card.name;
  const tag = document.createElement('span');
  tag.className = 'tag';
  tag.textContent = card.you ? 'you' : card.online ? 'online' : 'offline';
  head.append(dot, name, tag);

  const meta = document.createElement('div');
  meta.className = 'player-meta';
  meta.append(field('Place', card.place ?? DASH), field('Badges', card.badges));
  if (card.battle) {
    const battle = document.createElement('span');
    battle.className = 'battle';
    battle.textContent = 'In battle';
    meta.append(battle);
  }

  const party = document.createElement('ul');
  party.className = 'party';
  if (card.party.length === 0) {
    const row = document.createElement('li');
    const none = document.createElement('span');
    none.className = 'none';
    none.textContent = card.you ? 'No party reading yet.' : 'No party reported.';
    row.append(none);
    party.append(row);
  } else {
    for (const mon of card.party) party.append(monRow(mon));
  }

  article.append(head, meta, party);
  return article;
}

function field(label, value) {
  const span = document.createElement('span');
  span.append(document.createTextNode(`${label}: `));
  const strong = document.createElement('b');
  strong.textContent = value;
  span.append(strong);
  return span;
}

function monRow(mon) {
  const row = document.createElement('li');
  if (mon.dead) row.classList.add('dead');
  if (mon.egg) row.classList.add('egg');

  const slot = document.createElement('span');
  slot.className = 'slot';
  slot.textContent = mon.slot;

  const body = document.createElement('div');
  body.className = 'mon';
  const name = document.createElement('div');
  name.className = 'mon-name';
  name.textContent = mon.egg ? 'Egg' : mon.nickname || mon.species || DASH;
  if (!mon.egg && mon.nickname && mon.species) {
    const species = document.createElement('small');
    species.textContent = mon.species;
    name.append(species);
  }
  body.append(name);

  if (mon.item) {
    const item = document.createElement('span');
    item.className = 'mon-item';
    item.textContent = `Holds ${mon.item}`;
    body.append(item);
  }

  if (mon.percent !== null) {
    const bar = document.createElement('div');
    bar.className = `hp${mon.hpLevel === 'full' ? '' : ` ${mon.hpLevel}`}`;
    bar.setAttribute('role', 'img');
    bar.setAttribute('aria-label', `${mon.hp} of ${mon.maxHp} HP`);
    const fill = document.createElement('i');
    fill.style.width = `${mon.percent}%`;
    bar.append(fill);
    body.append(bar);
  }

  const level = document.createElement('span');
  level.className = 'lv';
  const hp = mon.hp !== null && mon.maxHp !== null ? `${mon.hp}/${mon.maxHp}` : DASH;
  level.textContent = mon.egg ? 'Egg' : `Lv ${mon.level ?? DASH} \u00b7 ${hp}`;

  row.append(slot, body, level);
  return row;
}
