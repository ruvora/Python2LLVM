from typing import Annotated

from fastapi import APIRouter, HTTPException, Path

from .providers import Active
from .schema import Consignment, Receipt

intake = APIRouter(prefix="/parcels")


@intake.get("/totals")
def totals(entries: Active) -> dict[str, int]:
    return {"bays": len(entries)}


@intake.post("/{bay}", status_code=201, response_model=Receipt)
async def receive(bay: str, parcel: Consignment, entries: Active) -> dict[str, str | int]:
    if bay in entries:
        raise HTTPException(status_code=409, detail="bay occupied")
    entries[bay] = parcel
    return {"bay": bay, "label": parcel.mark.text, "units": parcel.units, "internal": 17}


@intake.get("/{bay}", response_model=Receipt)
def lookup(bay: str, entries: Active) -> Receipt:
    if bay not in entries:
        raise HTTPException(status_code=404, detail="no parcel")
    parcel = entries[bay]
    return Receipt(bay=bay, label=parcel.mark.text, units=parcel.units)


@intake.get("/limit/{pieces:int}")
async def limit(pieces: Annotated[int, Path(strict=True, ge=2)]) -> int:
    return pieces * 2


@intake.delete("/{bay}", status_code=204)
def clear(bay: str, entries: Active) -> None:
    if bay not in entries:
        raise HTTPException(status_code=404, detail="no parcel")
    del entries[bay]
