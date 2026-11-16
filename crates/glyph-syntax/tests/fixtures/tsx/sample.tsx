// A view.
interface Props {
  title: string;
}

function label(props: Props): string {
  return props.title.trim();
}

export const View = (props: Props) => <div className="view">{label(props)}</div>;
