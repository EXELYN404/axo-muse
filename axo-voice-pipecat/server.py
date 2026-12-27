"""Axo Voice Pipecat server: real-time duplex voice pipeline on port 12002."""

import asyncio
import io
import os
import subprocess
from typing import AsyncGenerator

from fastapi import FastAPI, WebSocket
from fastapi.responses import JSONResponse

import edge_tts
from pipecat.audio.vad.silero import SileroVADAnalyzer
from pipecat.frames.frames import Frame
from pipecat.pipeline.pipeline import Pipeline
from pipecat.pipeline.runner import PipelineRunner
from pipecat.pipeline.task import PipelineTask
from pipecat.processors.aggregators.llm_context import LLMContext
from pipecat.processors.aggregators.llm_response_universal import LLMContextAggregatorPair
from pipecat.services.openai.llm import OpenAILLMService
from pipecat.services.tts_service import TTSService, TTSSettings
from pipecat.serializers.protobuf import ProtobufFrameSerializer
from pipecat.transports.websocket.fastapi import (
    FastAPIWebsocketParams,
    FastAPIWebsocketTransport,
)
from pipecat.frames.frames import LLMRunFrame, TTSAudioRawFrame

VOICES = {
    "gadis": "id-ID-GadisNeural",
    "ardi": "id-ID-ArdiNeural",
    "ava": "en-US-AvaNeural",
}


class EdgeTTSService(TTSService):
    """Free Edge TTS wrapper streaming PCM audio back to Pipecat."""

    def __init__(self, *, voice: str = "id-ID-GadisNeural", **kwargs):
        super().__init__(settings=TTSSettings(voice=voice, model=None, language=None), **kwargs)
        self._voice = voice

    async def run_tts(self, text: str, context_id: str) -> AsyncGenerator[Frame, None]:
        communicate = edge_tts.Communicate(text, self._voice)
        mp3 = bytearray()
        async for chunk in communicate.stream():
            if chunk.get("type") == "audio":
                mp3.extend(chunk["data"])
        if not mp3:
            return
        # Convert mp3 to raw 16-bit PCM via ffmpeg.
        proc = await asyncio.create_subprocess_exec(
            "ffmpeg",
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-ar",
            "16000",
            "-ac",
            "1",
            "pipe:1",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
        )
        stdout, _ = await proc.communicate(bytes(mp3))
        if not stdout:
            return
        chunk_size = 4096
        for offset in range(0, len(stdout), chunk_size):
            yield TTSAudioRawFrame(
                audio=stdout[offset : offset + chunk_size],
                sample_rate=16000,
                num_channels=1,
                context_id=context_id,
            )


app = FastAPI(title="Axo Voice Pipecat")


@app.get("/health")
async def health():
    return {"ok": True, "service": "axo-voice-pipecat", "port": 12002}


@app.websocket("/ws/call")
async def ws_call(websocket: WebSocket):
    await websocket.accept()

    transport = FastAPIWebsocketTransport(
        websocket=websocket,
        params=FastAPIWebsocketParams(
            audio_in_enabled=True,
            audio_out_enabled=True,
            vad_analyzer=SileroVADAnalyzer(),
            serializer=ProtobufFrameSerializer(),
        ),
    )

    llm = OpenAILLMService(
        api_key=os.getenv("AXO_API_KEY", "axo"),
        base_url=os.getenv("AXO_LLM_URL", "http://127.0.0.1:12000/v1"),
        model=os.getenv("AXO_LLM_MODEL", "openrouter/subquadratic/subq-savant-1.5"),
    )

    tts = EdgeTTSService(voice=os.getenv("AXO_TTS_VOICE", "id-ID-GadisNeural"))

    messages = [
        {
            "role": "system",
            "content": (
                "You are Axo, a warm personal phone assistant. "
                "Speak naturally in 1 to 3 short sentences. "
                "No markdown, no symbols, no lists."
            ),
        },
        {"role": "user", "content": "Start the call with a short greeting."},
    ]
    context = LLMContext(messages)
    user_aggregator, assistant_aggregator = LLMContextAggregatorPair(context)

    pipeline = Pipeline(
        [
            transport.input(),
            user_aggregator,
            llm,
            tts,
            transport.output(),
            assistant_aggregator,
        ]
    )

    task = PipelineTask(pipeline)
    runner = PipelineRunner()

    # Kick off an initial greeting.
    await task.queue_frames([LLMRunFrame()])

    await runner.run(task)


if __name__ == "__main__":
    import uvicorn

    uvicorn.run(app, host="0.0.0.0", port=int(os.getenv("AXO_VOICE_PORT", "12002")))