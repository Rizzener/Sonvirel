import type { ButtonHTMLAttributes, CSSProperties, ReactElement, ReactNode } from "react";
import { ContextMenu } from "@base-ui/react/context-menu";
import { Dialog } from "@base-ui/react/dialog";
import { Select } from "@base-ui/react/select";
import { Tooltip } from "@base-ui/react/tooltip";
import { Check, ChevronDown, X } from "lucide-react";

type TipProps = {
  text: ReactNode;
  shortcut?: string;
  children: ReactElement;
};

export function Tip({ text, shortcut, children }: TipProps) {
  if (!text) return children;
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        <Tooltip.Positioner className="tip-layer" sideOffset={7} collisionPadding={8}>
          <Tooltip.Popup className="tip">
            {text}{shortcut && <kbd>{shortcut}</kbd>}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "plain" | "outline" | "primary" | "stop";
  label?: string;
  tip?: string;
  shortcut?: string;
};

export function Button({
  variant = "plain", label, tip, shortcut, className = "", ...props
}: ButtonProps) {
  const button = (
    <button type="button" className={`button ${variant} ${className}`} aria-label={label} {...props} />
  );
  return <Tip text={tip ?? label} shortcut={shortcut}>{button}</Tip>;
}

export function Switch({ label, checked, onChange, disabled }: {
  label: string;
  checked: boolean;
  onChange: (value: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button type="button" className="toggle" role="switch" aria-label={label}
      aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)} />
  );
}

type Option = { id: string; label: string; hint?: string };

export function Segments({ label, items, value, disabled, onChange }: {
  label: string;
  items: readonly Option[];
  value: string;
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <div className="segments" role="group" aria-label={label}>
      {items.map((item) => (
        <Button key={item.id} aria-pressed={item.id === value} disabled={disabled}
          tip={item.hint} onClick={() => onChange(item.id)}>
          {item.label}
        </Button>
      ))}
    </div>
  );
}

export function Picker({ label, options, value, disabled, onChange, placeholder, icon }: {
  label: string;
  options: Option[];
  value: string;
  disabled?: boolean;
  onChange: (value: string) => void;
  placeholder: string;
  icon: ReactNode;
}) {
  const current = options.find((opt) => opt.id === value);
  const parts = current?.label.match(/^(.+?) \((.+)\)$/);
  return (
    <Select.Root value={current?.id ?? null} disabled={disabled || !options.length}
      onValueChange={(id) => { if (id) onChange(id); }}>
      <Select.Trigger className="picker" aria-label={label}>
        {icon}
        <Tip text={current?.label}>
          <span className="device">
            <small>{label}{parts && " · " + parts[2]}</small>
            <span>{parts?.[1] ?? current?.label ?? placeholder}</span>
          </span>
        </Tip>
        <ChevronDown size={16} />
      </Select.Trigger>
      <Select.Portal>
        <Select.Positioner className="popup-layer" align="start" sideOffset={5}
          alignItemWithTrigger={false} collisionPadding={8}>
          <Select.Popup className="popup options">
            <Select.List>
              {options.map((opt) => (
                <Select.Item className="menu-item" key={opt.id} value={opt.id}>
                  <span>
                    <Select.ItemText>{opt.label}</Select.ItemText>
                    {opt.hint && <small>{opt.hint}</small>}
                  </span>
                  <Select.ItemIndicator><Check size={16} /></Select.ItemIndicator>
                </Select.Item>
              ))}
            </Select.List>
          </Select.Popup>
        </Select.Positioner>
      </Select.Portal>
    </Select.Root>
  );
}

type MenuAction = {
  label: string;
  icon: ReactNode;
  disabled?: boolean;
  onClick: () => void;
};

export function Actions({ items, children }: { items: MenuAction[]; children: ReactElement }) {
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger render={children} />
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="popup-layer" collisionPadding={8}>
          <ContextMenu.Popup className="popup">
            {items.map(({ label, icon, ...action }) => (
              <ContextMenu.Item className="menu-item" key={label} {...action}>
                {icon}{label}
              </ContextMenu.Item>
            ))}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

export function Modal({ open, onClose, title, children }: {
  open: boolean;
  onClose: () => void;
  title: string;
  children: ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={(next) => { if (!next) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="backdrop" />
        <Dialog.Popup className="dialog">
          <div className="heading">
            <Dialog.Title>{title}</Dialog.Title>
            <Dialog.Close className="button plain icon" aria-label="Закрыть"><X /></Dialog.Close>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

export function Slider({ label, min, max, step = 1, value, display, hint, disabled, onChange, reset }: {
  label: string;
  min: number;
  max: number;
  step?: number;
  value: number;
  display: string;
  hint: string;
  disabled?: boolean;
  onChange: (value: number) => void;
  reset: number;
}) {
  return (
    <label className="slider">
      <span className="slider-label">
        <Tip text={hint}><span>{label}</span></Tip>
        <b>{display}</b>
      </span>
      <input type="range" min={min} max={max} step={step} disabled={disabled}
        aria-label={label} aria-valuetext={display} value={value}
        style={{ "--fill": `${(value - min) / (max - min) * 100}%` } as CSSProperties}
        onChange={(e) => onChange(e.currentTarget.valueAsNumber)}
        onDoubleClick={() => onChange(reset)} />
    </label>
  );
}

export function signed(value: number) {
  return (value > 0 ? "+" : "") + String(value).replace("-", "−").replace(".", ",");
}
