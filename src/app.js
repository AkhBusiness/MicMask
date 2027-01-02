const { invoke } = window.__TAURI__.core
const $ = (id) => document.getElementById(id)

// Every word the window shows is here, so another language only needs another list.
const text = {
  on: 'On',
  hear: 'Hear myself',
  microphone: 'Microphone',
  level: 'Microphone level',
  voice: 'Voice',
  own: 'Deeper / Higher',
  robot: 'Robot',
  radio: 'Radio',
  monster: 'Monster',
  child: 'Child',
  woman: 'Woman (AI)',
  man: 'Man (AI)',
  aiLoading: 'Loading the AI voice…',
  aiMissing: 'The AI voice files were not found',
  aiChoose: 'Choose their folder…',
  aiFetch: (mb) => `Download them (${mb} MB)`,
  aiFetching: (done, all) => `Downloading the AI voice files: ${done} of ${all} MB`,
  aiFetchFailed: 'The download did not work. Try again.',
  cancel: 'Cancel',
  aiNotThere: 'The AI voice files are not in that folder',
  aiNote: 'Not for pretending to be a real person.',
  aiError: 'The AI voice could not start',
  deeper: 'Deeper',
  normal: 'Normal',
  higher: 'Higher',
  starting: 'Starting…',
  sending: 'Sending to CABLE Input',
  noCable: 'VB-CABLE is not installed',
  cableError: 'CABLE Input could not be opened',
  micError: 'The microphone is not available',
  hearError: 'Your speakers could not be opened',
  cableIsSpeakers: 'Windows plays into the cable. Choose your own speakers in Windows.',
  delay: (ms) => `Delay ${ms} ms`,
  record: 'Record',
  play: 'Play',
  stop: 'Stop',
  recording: (s) => `Recording ${s} s`,
  recorded: (s) => `A test of ${s} s`,
  playing: (at, all) => `Playing ${at} of ${all} s`,
  recordFirst: 'Record a test first',
  noTape: 'Record a test, then play it to hear your voice'
}

for (const el of document.querySelectorAll('[data-text]')) el.textContent = text[el.dataset.text]
for (const el of document.querySelectorAll('[data-label]')) el.setAttribute('aria-label', text[el.dataset.label])

const chosenVoice = () => document.querySelector('input[name=voice]:checked').value

const isAi = (voice) => voice === 'woman' || voice === 'man'

// The slider means two things: how far to move your own voice, or how far to move an AI voice
// from the pitch MicMask fitted to it. Each keeps its own setting.
const sliderFor = { own: $('pitch').value, ai: '0' }
let sliderUse = 'own'

function sendVoice() {
  const voice = chosenVoice()
  const use = isAi(voice) ? 'ai' : 'own'
  if (use !== sliderUse && (isAi(voice) || voice === 'own')) {
    sliderFor[sliderUse] = $('pitch').value
    $('pitch').value = sliderFor[use]
    sliderUse = use
  }
  $('own').hidden = voice !== 'own' && !isAi(voice)
  $('ai-note').hidden = !isAi(voice)
  return invoke('set_voice', { on: $('on').checked, voice, semitones: Number($('pitch').value) })
}

async function listMicrophones() {
  const select = $('mic')
  const chosen = select.value
  const mics = await invoke('microphones').catch(() => [])
  select.replaceChildren(...mics.map((mic) => new Option(mic.name, mic.id)))
  const keep = mics.find((mic) => mic.id === chosen) ?? mics.find((mic) => mic.is_default)
  if (keep) select.value = keep.id
}

$('on').addEventListener('change', sendVoice)
$('pitch').addEventListener('input', sendVoice)
for (const choice of document.querySelectorAll('input[name=voice]')) choice.addEventListener('change', sendVoice)
$('hear').addEventListener('change', () => invoke('set_hear', { on: $('hear').checked }))
$('mic').addEventListener('change', () => invoke('set_microphone', { id: $('mic').value }))
$('mic').addEventListener('pointerdown', listMicrophones)

// The AI voice files are too big for the setup. The user says once where they are.
let modelsHint = ''
const savedModels = localStorage.getItem('models')
if (savedModels) invoke('set_models_folder', { folder: savedModels })
$('models').addEventListener('click', async () => {
  try {
    const folder = await invoke('choose_models_folder')
    if (folder) localStorage.setItem('models', folder)
    modelsHint = ''
  } catch {
    modelsHint = text.aiNotThere
  }
})

// Or MicMask fetches them, only when this button is clicked.
let fetching = false
let neededMb = 0
let neededAsked = 0
$('fetch').addEventListener('click', () => {
  modelsHint = ''
  invoke(fetching ? 'cancel_fetch' : 'fetch_models', fetching ? {} : { voice: chosenVoice() })
})

const speakerError = (detail) => (detail.includes('virtual cable') ? text.cableIsSpeakers : text.hearError)

// The test recorder: record the changed voice, then play it back.
let tapeState = 'empty'
let tapeHint = ''
$('record').addEventListener('click', () => {
  tapeHint = ''
  invoke('record', { on: tapeState !== 'recording' })
})
$('play').addEventListener('click', () => {
  tapeHint = tapeState === 'empty' ? text.recordFirst : ''
  invoke('play', { on: tapeState !== 'playing' })
})

function showTape(tape) {
  tapeState = tape.state
  const seconds = Math.round(tape.seconds)
  $('record').textContent = tape.state === 'recording' ? text.stop : text.record
  $('record').className = tape.state === 'recording' ? 'busy' : ''
  $('play').textContent = tape.state === 'playing' ? text.stop : text.play
  $('play').className = tape.state === 'playing' ? 'busy' : ''
  let message = text.noTape
  if (tape.state === 'recording') message = text.recording(seconds)
  else if (tape.state === 'playing') message = text.playing(Math.round(tape.position), seconds)
  else if (tape.state === 'error') message = speakerError(tape.detail)
  else if (tape.state === 'ready') message = text.recorded(seconds)
  else if (tapeHint) message = tapeHint
  $('tape').textContent = message
}

let shownLevel = 0

async function showStatus() {
  const s = await invoke('status').catch(() => null)
  if (!s) return
  showTape(s.tape)

  // The bar covers the loudest 60 decibels, and falls back slowly so it can be read.
  const now = s.level > 0 ? Math.max(0, 1 + (20 * Math.log10(s.level)) / 60) : 0
  shownLevel = Math.max(now, shownLevel * 0.85)
  const percent = Math.round(shownLevel * 100)
  $('level').style.width = `${percent}%`
  $('meter').setAttribute('aria-valuenow', percent)

  let message = text.starting
  let mood = ''
  if (s.mic.state === 'error') [message, mood] = [text.micError, 'bad']
  else if (s.cable.state === 'running') [message, mood] = [text.sending, 'good']
  else if (s.cable.state === 'missing') [message, mood] = [text.noCable, 'bad']
  else if (s.cable.state === 'error') [message, mood] = [text.cableError, 'bad']
  if ($('hear').checked && s.monitor.state === 'error' && s.mic.state !== 'error') [message, mood] = [speakerError(s.monitor.detail), 'bad']
  const aiChosen = $('on').checked && isAi(chosenVoice())
  if (aiChosen && s.mic.state !== 'error') {
    if (s.ai.state === 'loading') [message, mood] = [text.aiLoading, '']
    else if (s.ai.state === 'missing') [message, mood] = [modelsHint || text.aiMissing, 'bad']
    else if (s.ai.state === 'error') [message, mood] = [text.aiError, 'bad']
  }
  // While the files are missing: fetch them or say where they are.
  const missing = aiChosen && s.ai.state === 'missing'
  fetching = s.fetch.state === 'running'
  if (missing && fetching) [message, mood] = [text.aiFetching(s.fetch.done_mb, s.fetch.total_mb), '']
  else if (missing && s.fetch.state === 'error' && !modelsHint) [message, mood] = [text.aiFetchFailed, 'bad']
  if (missing && !fetching && Date.now() - neededAsked > 1000) {
    neededAsked = Date.now()
    invoke('models_needed', { voice: chosenVoice() }).then((mb) => (neededMb = mb)).catch(() => {})
  }
  $('fetch').hidden = !missing || (!fetching && !neededMb)
  $('fetch').textContent = fetching ? text.cancel : text.aiFetch(neededMb)
  $('models').hidden = !missing || fetching
  $('state').textContent = message
  $('state').className = mood

  const path = s.cable.state === 'running' ? s.cable : s.monitor.state === 'running' ? s.monitor : null
  $('delay').textContent = path && path.delay_ms > 0 ? text.delay(Math.round(path.delay_ms)) : ''
}

listMicrophones()
sendVoice()
setInterval(showStatus, 100)
