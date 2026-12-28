from typing import Annotated

from fastapi import APIRouter, Depends, HTTPException, Request
from pydantic import BaseModel, ConfigDict, Field

from .dependencies import visit

router = APIRouter()


class ReservationInput(BaseModel):
    model_config = ConfigDict(extra="forbid")
    sku: str = Field(min_length=1)
    units: int = Field(ge=1)


class ReservationPublic(BaseModel):
    sku: str
    reserved: int
    remaining: int
    visits: list[int]


@router.post("/reservations", status_code=201, response_model=ReservationPublic)
async def submit_reservation(payload: ReservationInput, request: Request,
                             first: Annotated[int, Depends(visit)],
                             second: Annotated[int, Depends(visit)],
                             fresh: Annotated[int, Depends(visit, use_cache=False)]):
    inventory = request.app.state.inventory
    available = inventory.get(payload.sku)
    if available is None or payload.units > available:
        raise HTTPException(status_code=409, detail="insufficient stock")
    # This read/check/write stays on the request executor without suspension.
    remaining = available - payload.units
    inventory[payload.sku] = remaining
    return {"sku": payload.sku, "reserved": payload.units, "remaining": remaining,
            "visits": [first, second, fresh], "internal_previous_stock": available}
