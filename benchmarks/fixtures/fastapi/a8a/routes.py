from typing import Annotated

from fastapi import APIRouter, Depends, HTTPException, Request

from models import CardInput, CardView

router = APIRouter(prefix="/cards")


def catalog(request: Request) -> dict[str, CardInput]:
    return request.app.state.cards


Catalog = Annotated[dict[str, CardInput], Depends(catalog)]


@router.get("/summary")
def summary(cards: Catalog) -> dict[str, int]:
    return {"size": len(cards)}


@router.post("/{key}", status_code=201, response_model=CardView)
async def create_card(key: str, payload: CardInput, cards: Catalog) -> dict[str, str | int]:
    if key in cards:
        raise HTTPException(status_code=409, detail="card exists")
    cards[key] = payload
    return {"key": key, "label": payload.details.label, "count": payload.copies, "internal": 7}


@router.get("/{key}", response_model=CardView)
def get_card(key: str, cards: Catalog) -> CardView:
    if key not in cards:
        raise HTTPException(status_code=404, detail="card not found")
    card = cards[key]
    return CardView(key=key, label=card.details.label, count=card.copies)


@router.put("/{key}", response_model=CardView)
def replace_card(key: str, payload: CardInput, cards: Catalog) -> CardView:
    if key not in cards:
        raise HTTPException(status_code=404, detail="card not found")
    cards[key] = payload
    return CardView(key=key, label=payload.details.label, count=payload.copies)


@router.delete("/{key}", status_code=204)
def delete_card(key: str, cards: Catalog) -> None:
    if key not in cards:
        raise HTTPException(status_code=404, detail="card not found")
    del cards[key]
