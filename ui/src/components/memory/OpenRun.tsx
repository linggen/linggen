import { useNavigate } from 'react-router-dom';
import { selectRun } from '../../lib/selectRun';

/** Open a mission run using the main session list's selection state. */
export function OpenRun({ sessionId }: { sessionId: string }) {
  const navigate = useNavigate();
  const open = () => { selectRun(sessionId); navigate('/'); };
  return <button className="text-xs text-blue-600 underline dark:text-blue-400" onClick={open}>Open the run</button>;
}
