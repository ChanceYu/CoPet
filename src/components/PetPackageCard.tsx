import { convertFileSrc } from "@tauri-apps/api/core";
import { Check, Trash2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type { MouseEvent as ReactMouseEvent, ReactNode } from "react";

import type { PetSummary } from "../lib/appTypes";
import { PetSprite } from "./PetSprite";
import { Checkbox } from "./ui/checkbox";

const HOVER_SPRITE_PRELOAD_DELAY_MS = 75;
const decodedSpriteUrls = new Set<string>();

function preloadSpriteSheet(url: string): Promise<void> {
  if (decodedSpriteUrls.has(url)) {
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    const img = new Image();
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      decodedSpriteUrls.add(url);
      resolve();
    };
    img.onload = () => {
      if (typeof img.decode === "function") {
        img.decode().then(finish, finish);
      } else {
        finish();
      }
    };
    img.onerror = finish;
    img.src = url;
  });
}

export type PetPackageCardProps = {
  active?: boolean;
  busy?: boolean;
  checked?: boolean;
  mode: "installed" | "preview";
  onRemove?: (pet: PetSummary) => void;
  onSelect?: (pet: PetSummary) => void;
  onToggleChecked?: (pet: PetSummary) => void;
  pet: PetSummary;
  secondaryText?: ReactNode;
  strings: {
    currentPet: string;
    customBadge: string;
    remove: string;
    selectPreview?: string;
  };
};

const stopActionClick = (event: ReactMouseEvent<HTMLButtonElement>) => {
  event.stopPropagation();
};

export function PetPackageCard({
  active = false,
  busy = false,
  checked = false,
  mode,
  onRemove,
  onSelect,
  onToggleChecked,
  pet,
  secondaryText,
  strings,
}: PetPackageCardProps) {
  const [isHovered, setIsHovered] = useState(false);
  const hasPreview = Boolean(pet.previewPath);
  const spriteUrl = useMemo(
    () => convertFileSrc(pet.spritePath),
    [pet.spritePath],
  );
  const [spriteReady, setSpriteReady] = useState(
    () => !hasPreview || decodedSpriteUrls.has(spriteUrl),
  );

  useEffect(() => {
    setSpriteReady(!hasPreview || decodedSpriteUrls.has(spriteUrl));
  }, [hasPreview, spriteUrl]);

  useEffect(() => {
    if (!isHovered || !hasPreview || spriteReady) {
      return;
    }
    let cancelled = false;
    const timerId = window.setTimeout(() => {
      void preloadSpriteSheet(spriteUrl).then(() => {
        if (!cancelled) {
          setSpriteReady(true);
        }
      });
    }, HOVER_SPRITE_PRELOAD_DELAY_MS);

    return () => {
      cancelled = true;
      window.clearTimeout(timerId);
    };
  }, [hasPreview, isHovered, spriteReady, spriteUrl]);

  const animateHover = isHovered && (!hasPreview || spriteReady);
  const cardComposed = {
    bodySpriteRow: animateHover
      ? "waving"
      : active && !hasPreview
        ? "waving"
        : "idle",
    emotionOverlay: null,
    dragging: false,
  } as const;

  const handleMainClick = () => {
    if (mode === "preview") {
      onToggleChecked?.(pet);
      return;
    }

    onSelect?.(pet);
  };

  const previewSelectLabel = strings.selectPreview
    ? `${strings.selectPreview} ${pet.displayName}`
    : `Select ${pet.displayName}`;

  return (
    <article
      className="pet-card"
      data-active={active}
      data-mode={mode}
      data-pet-id={pet.id}
      onPointerEnter={() => setIsHovered(true)}
      onPointerLeave={() => setIsHovered(false)}
    >
      <div className="pet-card-top-row">
        <span className="pet-card-preview-identity">
          {mode === "preview" ? (
            <Checkbox
              aria-label={previewSelectLabel}
              checked={checked}
              className="pet-card-checkbox"
              disabled={busy}
              onClick={(event) => event.stopPropagation()}
              onCheckedChange={() => onToggleChecked?.(pet)}
            />
          ) : null}
          <span className="pet-card-id">{pet.slug}</span>
        </span>
        <div className="pet-card-top-actions">
          {active ? (
            <span
              className="pet-card-pill pet-card-status pet-card-current-status"
              title={strings.currentPet}
            >
              <Check aria-hidden="true" />
            </span>
          ) : null}
          {onRemove ? (
            <button
              className="pet-card-pill pet-card-action"
              disabled={busy}
              onClick={(event) => {
                stopActionClick(event);
                onRemove(pet);
              }}
              title={strings.remove}
              type="button"
            >
              <Trash2 aria-hidden="true" />
            </button>
          ) : null}
        </div>
      </div>
      <button
        aria-label={pet.displayName}
        aria-pressed={mode === "preview" ? checked : undefined}
        className="pet-card-main"
        disabled={busy}
        onClick={handleMainClick}
        type="button"
      >
        <span className="pet-card-preview">
          <PetSprite
            animated={animateHover}
            pet={pet}
            composed={cardComposed}
            scale={0.34}
            usePreview={hasPreview && !animateHover}
          />
        </span>
        <span className="pet-card-copy">
          <span className="pet-card-name">
            <span className="pet-card-name-text">{pet.displayName}</span>
            {mode === "installed" && !pet.builtIn ? (
              <span
                className="pet-card-custom-badge"
                data-testid="pet-card-custom-badge"
              >
                {strings.customBadge}
              </span>
            ) : null}
          </span>
          <span className="pet-card-description">
            {secondaryText ?? pet.description}
          </span>
        </span>
      </button>
    </article>
  );
}
