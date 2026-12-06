precision highp int;
#ifdef GL_ES
precision highp float;
#endif

uniform vec4 ig_color_value;

void main()
{
	gl_FragColor = ig_color_value;
}